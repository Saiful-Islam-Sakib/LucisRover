//! Cloud and remote drives (SFTP, FTP, WebDAV, S3, Google Drive, OneDrive, Dropbox), mounted as
//! drive letters by rclone + WinFsp so every feature of the app (and every other program) works
//! on them.
//!
//! Connection settings without secrets live in `cloud.json`. Everything rclone needs (passwords,
//! keys, OAuth tokens) lives in `cloud-rclone.conf`, an rclone config encrypted with a random key
//! kept in Windows Credential Manager. Mounts are child processes in a kill-on-close job object,
//! so they end with the app.

use std::{
    collections::{BTreeMap, HashMap},
    io::Read,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, Mutex, atomic::AtomicBool},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::platform::dirs::AppDirs;
use crate::platform::process::CREATE_NO_WINDOW;

mod backend;
mod command;
mod config;
mod metadata;
mod protocol;

pub use backend::Inspection;
use command::{mutate as run_mutation, read as run};
pub use metadata::{Change, ChangeRecord, Metadata, Receipt, RecoveryReview, SnapshotChoice, load};
pub(crate) use metadata::{ResolutionWork, SnapshotResolution};

pub const FILE: &str = "cloud.json";
const CONF: &str = "cloud-rclone.conf";
const CRED_TARGET: &str = "LucisRover/cloud-config-key";
/// winget package ids.
pub const RCLONE_PKG: &str = "Rclone.Rclone";
pub const WINFSP_PKG: &str = "WinFsp.WinFsp";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Kind {
    Sftp,
    Ftp,
    WebDav,
    S3,
    Drive,
    OneDrive,
    Dropbox,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldKind {
    Text,
    /// Never written to `cloud.json`; empty when editing means "unchanged".
    Secret,
    Port,
    Choice(&'static [(&'static str, &'static str)]),
    Check,
}

#[derive(Debug, Clone, Copy)]
pub struct Field {
    pub key: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub kind: FieldKind,
    pub default: &'static str,
    pub required: bool,
}

const fn f(
    key: &'static str,
    label: &'static str,
    hint: &'static str,
    kind: FieldKind,
    default: &'static str,
    required: bool,
) -> Field {
    Field {
        key,
        label,
        hint,
        kind,
        default,
        required,
    }
}

use FieldKind::{Check, Choice, Port, Secret, Text};

const SFTP: &[Field] = &[
    f("host", "Server", "sftp.example.com", Text, "", true),
    f("port", "Port", "22", Port, "22", false),
    f("user", "User name", "", Text, "", false),
    f(
        "pass",
        "Password",
        "Leave empty to use a key file or ssh-agent",
        Secret,
        "",
        false,
    ),
    f(
        "key_file",
        "Private key file",
        r"Optional, e.g. C:\Users\me\.ssh\id_ed25519",
        Text,
        "",
        false,
    ),
    f(
        "key_file_pass",
        "Key passphrase",
        "Only if the key has one",
        Secret,
        "",
        false,
    ),
];

const FTP_TLS: &[(&str, &str)] = &[
    ("none", "None (plain FTP)"),
    ("explicit", "Explicit TLS (FTPES)"),
    ("implicit", "Implicit TLS (FTPS)"),
];

const FTP: &[Field] = &[
    f("host", "Server", "ftp.example.com", Text, "", true),
    f("port", "Port", "21", Port, "21", false),
    f("user", "User name", "anonymous", Text, "", false),
    f("pass", "Password", "", Secret, "", false),
    f("tls", "Encryption", "", Choice(FTP_TLS), "explicit", false),
    f(
        "no_check_certificate",
        "Don't verify the server's certificate",
        "",
        Check,
        "false",
        false,
    ),
];

const DAV_VENDORS: &[(&str, &str)] = &[
    ("other", "Other"),
    ("nextcloud", "Nextcloud"),
    ("owncloud", "ownCloud"),
    ("sharepoint", "SharePoint Online"),
    ("sharepoint-ntlm", "SharePoint on-premises (NTLM)"),
    ("fastmail", "Fastmail Files"),
];

const WEBDAV: &[Field] = &[
    f(
        "url",
        "Address",
        "https://cloud.example.com/remote.php/dav/files/me",
        Text,
        "",
        true,
    ),
    f(
        "vendor",
        "Server type",
        "",
        Choice(DAV_VENDORS),
        "other",
        false,
    ),
    f("user", "User name", "", Text, "", false),
    f("pass", "Password", "", Secret, "", false),
];

const S3_PROVIDERS: &[(&str, &str)] = &[
    ("AWS", "Amazon S3"),
    ("Cloudflare", "Cloudflare R2"),
    ("Minio", "MinIO"),
    ("Wasabi", "Wasabi"),
    ("Other", "Other S3-compatible"),
];

const S3: &[Field] = &[
    f(
        "provider",
        "Service",
        "",
        Choice(S3_PROVIDERS),
        "AWS",
        false,
    ),
    f("access_key_id", "Access key ID", "", Text, "", true),
    f(
        "secret_access_key",
        "Secret access key",
        "",
        Secret,
        "",
        true,
    ),
    f(
        "region",
        "Region",
        "e.g. us-east-1 (R2: auto)",
        Text,
        "",
        false,
    ),
    f(
        "endpoint",
        "Endpoint",
        "Needed for R2, MinIO, Wasabi and others",
        Text,
        "",
        false,
    ),
];

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Sftp,
        Kind::Ftp,
        Kind::WebDav,
        Kind::S3,
        Kind::Drive,
        Kind::OneDrive,
        Kind::Dropbox,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Sftp => "SFTP / SSH",
            Kind::Ftp => "FTP / FTPS",
            Kind::WebDav => "WebDAV",
            Kind::S3 => "Amazon S3",
            Kind::Drive => "Google Drive",
            Kind::OneDrive => "OneDrive",
            Kind::Dropbox => "Dropbox",
        }
    }

    pub fn blurb(self) -> &'static str {
        match self {
            Kind::Sftp => "Linux servers, NAS, Raspberry Pi",
            Kind::Ftp => "Web hosts and older servers",
            Kind::WebDav => "Nextcloud, ownCloud, SharePoint",
            Kind::S3 => "Also R2, MinIO, Wasabi",
            Kind::Drive => "Sign in with Google",
            Kind::OneDrive => "Personal or work/school",
            Kind::Dropbox => "Sign in with Dropbox",
        }
    }

    fn rclone_type(self) -> &'static str {
        match self {
            Kind::Sftp => "sftp",
            Kind::Ftp => "ftp",
            Kind::WebDav => "webdav",
            Kind::S3 => "s3",
            Kind::Drive => "drive",
            Kind::OneDrive => "onedrive",
            Kind::Dropbox => "dropbox",
        }
    }

    /// Signs in through the browser instead of a password.
    pub fn oauth(self) -> bool {
        matches!(self, Kind::Drive | Kind::OneDrive | Kind::Dropbox)
    }

    pub fn fields(self) -> &'static [Field] {
        match self {
            Kind::Sftp => SFTP,
            Kind::Ftp => FTP,
            Kind::WebDav => WEBDAV,
            Kind::S3 => S3,
            Kind::Drive | Kind::OneDrive | Kind::Dropbox => &[],
        }
    }

    /// (label, hint) of the "which folder" field.
    pub fn root_label(self) -> (&'static str, &'static str) {
        match self {
            Kind::S3 => ("Bucket", "my-bucket  or  my-bucket/photos"),
            Kind::Sftp => ("Folder", "Optional; empty = your home folder"),
            _ => ("Folder", "Optional; empty = the top folder"),
        }
    }
}

/// A saved connection (no secrets).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conn {
    /// rclone remote name, e.g. `mp1a2b3c`.
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Non-secret field values.
    #[serde(default)]
    pub values: BTreeMap<String, String>,
    #[serde(default)]
    pub root: String,
    /// `None` = the first free letter from Z down.
    #[serde(default)]
    pub letter: Option<char>,
    #[serde(default = "yes")]
    pub automount: bool,
    #[serde(default)]
    pub read_only: bool,
}

fn yes() -> bool {
    true
}

impl Conn {
    /// Where it points, for tooltips: `user@host`, the WebDAV address, the bucket…
    pub fn summary(&self) -> String {
        let v = |k: &str| self.values.get(k).map(String::as_str).unwrap_or("");
        let base = match self.kind {
            Kind::Sftp | Kind::Ftp => {
                let scheme = if self.kind == Kind::Sftp {
                    "sftp"
                } else {
                    "ftp"
                };
                match v("user") {
                    "" => format!("{scheme}://{}", v("host")),
                    u => format!("{scheme}://{u}@{}", v("host")),
                }
            }
            Kind::WebDav => v("url").to_owned(),
            Kind::S3 => format!(
                "{} › {}",
                S3_PROVIDERS
                    .iter()
                    .find(|(k, _)| *k == v("provider"))
                    .map_or("S3", |(_, l)| *l),
                self.root
            ),
            k => k.label().to_owned(),
        };
        if self.kind != Kind::S3 && !self.root.is_empty() {
            format!("{base} › {}", self.root)
        } else {
            base
        }
    }

    fn remote(&self) -> String {
        format!("{}:{}", self.id, self.root.trim())
    }
}

/// A fresh rclone remote name.
pub fn new_id(taken: &[Conn]) -> Result<String, String> {
    new_id_with(taken, lucis_rover_platform::random::bytes::<3>)
}

fn new_id_with(
    taken: &[Conn],
    mut random: impl FnMut() -> std::io::Result<[u8; 3]>,
) -> Result<String, String> {
    for _ in 0..128 {
        let r = random().map_err(|error| {
            format!("Couldn't securely generate a cloud connection ID: {error}")
        })?;
        let id = format!("mp{}", hex(&r));
        if !taken.iter().any(|c| c.id == id) {
            return Ok(id);
        }
    }
    Err("Couldn't allocate an unused cloud connection ID. Try again.".into())
}

/// Checks the form; `secrets_kept` is true when editing (empty secret = unchanged).
pub fn validate(
    kind: Kind,
    name: &str,
    values: &BTreeMap<String, String>,
    root: &str,
    secrets_kept: bool,
) -> Result<(), String> {
    if name.trim().is_empty() {
        return Err("Give the connection a name.".into());
    }
    for fd in kind.fields() {
        let v = values.get(fd.key).map(|s| s.trim()).unwrap_or("");
        if fd.required && v.is_empty() && !(secrets_kept && fd.kind == Secret) {
            return Err(format!("Enter the {}.", fd.label.to_lowercase()));
        }
        if fd.kind == Port && !v.is_empty() && v.parse::<u16>().map_or(true, |p| p == 0) {
            return Err(format!("{} must be a number from 1 to 65535.", fd.label));
        }
    }
    if kind == Kind::WebDav {
        let url = values.get("url").map(|s| s.trim()).unwrap_or("");
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err("The address must start with https:// or http://.".into());
        }
    }
    if kind == Kind::S3 && root.trim().trim_matches('/').is_empty() {
        return Err("Enter the bucket name.".into());
    }
    Ok(())
}

/// `key=value` arguments for `rclone config create/update`.
fn config_pairs(kind: Kind, values: &BTreeMap<String, String>, update: bool) -> Vec<String> {
    let mut out = Vec::new();
    let get = |k: &str| values.get(k).map(|s| s.trim()).unwrap_or("");
    for fd in kind.fields() {
        let v = get(fd.key);
        match (fd.key, fd.kind) {
            ("tls", _) if kind == Kind::Ftp => {
                let tls = if v.is_empty() { fd.default } else { v };
                out.push(format!("tls={}", tls == "implicit"));
                out.push(format!("explicit_tls={}", tls == "explicit"));
            }
            (_, Secret) if v.is_empty() => {}
            (_, Check) => out.push(format!("{}={}", fd.key, v == "true")),
            _ if v.is_empty() && !update => {}
            _ => out.push(format!("{}={v}", fd.key)),
        }
    }
    match kind {
        Kind::Drive => out.push("scope=drive".into()),
        Kind::S3 => out.push("env_auth=false".into()),
        _ => {}
    }
    out
}

/// The last meaningful line of rclone's log output, without timestamps and levels.
pub fn clean_error(log: &str) -> String {
    let lines: Vec<String> = log
        .lines()
        .map(|l| {
            let mut s = l.trim();
            // "2026/12/05 08:44:14 "
            if let Some((timestamp, rest)) = s.split_at_checked(20)
                && timestamp
                    .bytes()
                    .enumerate()
                    .all(|(index, byte)| match index {
                        4 | 7 => byte == b'/',
                        10 | 19 => byte == b' ',
                        13 | 16 => byte == b':',
                        _ => byte.is_ascii_digit(),
                    })
            {
                s = rest.trim_start();
            }
            for p in ["CRITICAL:", "ERROR :", "ERROR:", "NOTICE:", "Fatal error:"] {
                if let Some(rest) = s.strip_prefix(p) {
                    s = rest.trim_start();
                }
            }
            s.to_owned()
        })
        .filter(|l| !l.is_empty() && !l.starts_with("Usage:"))
        .collect();
    let important = lines.iter().rev().find(|l| {
        let low = l.to_lowercase();
        low.contains("error") || low.contains("failed") || low.contains("couldn't")
    });
    let msg = important
        .or(lines.last())
        .cloned()
        .unwrap_or_else(|| "rclone stopped without saying why.".into());
    let msg = msg
        .strip_prefix("Failed to create file system for ")
        .and_then(|r| r.split_once(": "))
        .map_or(msg.clone(), |(_, r)| r.to_owned());
    let mut m = msg;
    if m.len() > 300 {
        let cut = (0..=300)
            .rev()
            .find(|&i| m.is_char_boundary(i))
            .unwrap_or(0);
        m.truncate(cut);
        m.push('…');
    }
    m
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Is WinFsp (the driver rclone mounts with) installed?
pub fn winfsp_installed() -> bool {
    if let Some(v) = std::env::var_os("LUCIS_ROVER_WINFSP") {
        return v == "1";
    }
    winfsp_dll().is_some()
}

/// WinFsp's main DLL, if WinFsp is installed.
pub fn winfsp_dll() -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = [r"C:\Program Files (x86)\WinFsp", r"C:\Program Files\WinFsp"]
        .iter()
        .map(PathBuf::from)
        .collect();
    if let Some(d) = winfsp_dir_from_registry() {
        dirs.insert(0, d);
    }
    dirs.iter()
        .map(|d| d.join(r"bin\winfsp-x64.dll"))
        .find(|p| p.is_file())
}

fn winfsp_dir_from_registry() -> Option<PathBuf> {
    use windows::{
        Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW},
        core::w,
    };
    let mut buf = [0u16; 512];
    let mut size = (buf.len() * 2) as u32;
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

/// Finds rclone.exe: `LUCIS_ROVER_RCLONE`, the copy shipped in the app's `tools` folder, PATH, then where winget/scoop/choco put it (an install
/// made while the app runs isn't on this process's PATH yet).
pub fn find_rclone() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LUCIS_ROVER_RCLONE") {
        return Some(PathBuf::from(p)).filter(|p| p.is_file());
    }
    if let Some(p) = crate::tools::bundled("rclone.exe") {
        return Some(p);
    }
    let mut cands: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| {
            std::env::split_paths(&p)
                .map(|d| d.join("rclone.exe"))
                .collect()
        })
        .unwrap_or_default();
    if let Some(local) = dirs::data_local_dir() {
        cands.push(local.join(r"Microsoft\WinGet\Links\rclone.exe"));
        if let Ok(rd) = std::fs::read_dir(local.join(r"Microsoft\WinGet\Packages")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().starts_with("Rclone.Rclone")
                    && let Ok(inner) = std::fs::read_dir(e.path())
                {
                    cands.extend(inner.flatten().map(|i| i.path().join("rclone.exe")));
                    cands.push(e.path().join("rclone.exe"));
                }
            }
        }
    }
    if let Some(home) = dirs::home_dir() {
        cands.push(home.join(r"scoop\shims\rclone.exe"));
    }
    cands.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\rclone.exe"));
    cands.push(PathBuf::from(r"C:\Program Files\rclone\rclone.exe"));
    cands.into_iter().find(|p| p.is_file())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tools {
    pub rclone: Option<PathBuf>,
    pub winfsp: bool,
    pub checked: bool,
}

impl Tools {
    pub fn detect() -> Self {
        Self {
            rclone: find_rclone(),
            winfsp: winfsp_installed(),
            checked: true,
        }
    }

    pub fn ready(&self) -> bool {
        self.rclone.is_some() && self.winfsp
    }

    /// winget ids of what's missing.
    pub fn missing(&self) -> Vec<&'static str> {
        let mut v = Vec::new();
        if self.rclone.is_none() {
            v.push(RCLONE_PKG);
        }
        if !self.winfsp {
            v.push(WINFSP_PKG);
        }
        v
    }
}

/// rclone with our encrypted config.
#[derive(Clone)]
struct Rc {
    exe: PathBuf,
    conf: PathBuf,
    key: String,
}

impl Rc {
    fn existing() -> Result<(Self, lucis_rover_platform::credentials::StoreLock), String> {
        let exe = find_rclone().ok_or("rclone isn't installed.")?;
        let dir = AppDirs::discover()
            .data
            .ok_or("There's no settings folder.")?;
        let conf = config::backend_path(&dir.join(CONF))?;
        let (key, lock) = config::existing_key(&conf, &config::credential_target())?;
        Ok((Self { exe, conf, key }, lock))
    }

    /// Finds rclone, gets (or makes) the config key, and makes sure the config file exists and
    /// is encrypted.
    fn open() -> Result<Self, String> {
        let exe = find_rclone().ok_or("rclone isn't installed.")?;
        let dir = AppDirs::discover()
            .data
            .ok_or("There's no settings folder.")?;
        let conf = config::backend_path(&dir.join(CONF))?;
        let parent = conf
            .parent()
            .ok_or("The cloud configuration has no parent folder.")?;
        lucis_rover_ops::osfs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let (prepared, _key_lock) = config::prepare(&conf, &config::credential_target())?;
        let rc = Self {
            exe,
            conf,
            key: prepared.key,
        };
        if !prepared.encrypted {
            rc.ensure_encrypted()?;
        }
        Ok(rc)
    }

    fn ensure_encrypted(&self) -> Result<(), String> {
        let mut cmd = Command::new(&self.exe);
        command::isolate_environment(&mut cmd, std::env::vars_os().map(|(name, _)| name));
        cmd.arg("--config")
            .arg(&self.conf)
            .args(["config", "encryption", "set"])
            .args(["--password-command", "cmd /d /c echo %MP_NEWKEY%"])
            .env("MP_NEWKEY", &self.key)
            .env_remove("RCLONE_CONFIG_PASS");
        let reply = run_mutation(cmd)?;
        config::confirm_encrypted(&self.conf)?;
        if let Some(warning) = reply.warning {
            return Err(format!(
                "Configuration encryption returned diagnostics: {warning}. The encrypted file and key were kept; review before continuing."
            ));
        }
        Ok(())
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.exe);
        command::isolate_environment(&mut c, std::env::vars_os().map(|(name, _)| name));
        c.arg("--config")
            .arg(&self.conf)
            .arg("--ask-password=false")
            .env("RCLONE_CONFIG_PASS", &self.key);
        c
    }

    fn run(&self, args: &[&str], secs: u64, cancel: Option<&AtomicBool>) -> Result<String, String> {
        let mut c = self.cmd();
        c.args(args);
        run(c, Duration::from_secs(secs), cancel)
    }

    fn mutate(&self, args: &[&str]) -> Result<command::Reply, String> {
        let mut command = self.cmd();
        command.args(args);
        run_mutation(command)
    }
}

/// Pulls the token JSON out of `rclone authorize` output.
fn parse_token(out: &str) -> Option<String> {
    let body = match (out.find("--->"), out.find("<---End paste")) {
        (Some(a), Some(b)) if b > a => &out[a + 4..b],
        _ => out,
    };
    body.lines()
        .map(str::trim)
        .find(|l| l.starts_with('{') && l.contains("access_token"))
        .map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Off,
    Connecting,
    On(char),
    Error(String),
}

/// A background step the UI waits on (saving, installing).
#[derive(Default)]
pub struct Task {
    pub progress: Mutex<String>,
    pub done: Mutex<Option<Result<(), String>>>,
    pub cancel: AtomicBool,
}

impl Task {
    fn set(&self, s: &str) {
        *self.progress.lock().unwrap() = s.to_owned();
    }

    pub fn result(&self) -> Option<Result<(), String>> {
        self.done.lock().unwrap().clone()
    }
}

struct Mount {
    child: Child,
    log: Arc<Mutex<String>>,
}

#[derive(Default)]
struct Inner {
    status: HashMap<String, Status>,
    mounts: HashMap<String, Mount>,
    job: Option<isize>,
    tools: Tools,
    startup: Option<Arc<AtomicBool>>,
    connections: Arc<AtomicBool>,
}

impl Inner {
    fn begin_connect(&mut self, id: &str, startup: Option<&AtomicBool>) -> Option<Arc<AtomicBool>> {
        if self.connections.load(std::sync::atomic::Ordering::Acquire)
            || startup.is_some_and(|cancelled| cancelled.load(std::sync::atomic::Ordering::Acquire))
            || matches!(
                self.status.get(id),
                Some(Status::Connecting | Status::On(_))
            )
        {
            return None;
        }
        self.status.insert(id.to_owned(), Status::Connecting);
        Some(self.connections.clone())
    }

    fn pause_configuration(&mut self) -> Result<(), String> {
        if !self.mounts.is_empty()
            || self
                .status
                .values()
                .any(|status| matches!(status, Status::Connecting | Status::On(_)))
        {
            return Err("Disconnect cloud drives before changing saved connections. Active uploads will not be stopped automatically.".into());
        }
        self.connections
            .store(true, std::sync::atomic::Ordering::Release);
        if let Some(startup) = &self.startup {
            startup.store(true, std::sync::atomic::Ordering::Release);
        }
        Ok(())
    }
}

type Repaint = Arc<dyn Fn() + Send + Sync>;

/// Owns the mounts.
#[derive(Clone)]
pub struct Cloud {
    inner: Arc<Mutex<Inner>>,
    repaint: Repaint,
}

impl Default for Cloud {
    fn default() -> Self {
        Self::new(Arc::new(|| {}))
    }
}

impl Cloud {
    pub fn configuration_lease(
        &self,
    ) -> Result<lucis_rover_platform::credentials::StoreLock, String> {
        let writer = lucis_rover_platform::credentials::StoreLock::acquire(Duration::from_secs(30))
            .map_err(|error| format!("Couldn't serialize cloud configuration changes: {error}"))?;
        let inner = self.inner.lock().map_err(|_| {
            "Cloud drive ownership is unavailable after an earlier task failure. No configuration command was started.".to_owned()
        })?;
        if !inner.mounts.is_empty() {
            return Err("A cloud drive completed an earlier connection request. Disconnect it before changing configuration; no configuration command was started.".into());
        }
        Ok(writer)
    }

    pub fn new(repaint: Repaint) -> Self {
        Self {
            inner: Default::default(),
            repaint,
        }
    }

    pub fn status(&self, id: &str) -> Status {
        self.inner
            .lock()
            .unwrap()
            .status
            .get(id)
            .cloned()
            .unwrap_or(Status::Off)
    }

    pub fn tools(&self) -> Tools {
        self.inner.lock().unwrap().tools.clone()
    }

    /// Re-checks rclone and WinFsp in the background.
    pub fn refresh_tools(&self) {
        let me = self.clone();
        thread::spawn(move || {
            let t = Tools::detect();
            me.inner.lock().unwrap().tools = t;
            (me.repaint)();
        });
    }

    /// Detects the tools, then mounts the connections marked "connect at startup".
    pub fn start(&self, conns: Vec<Conn>) {
        let me = self.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self
            .inner
            .lock()
            .unwrap()
            .startup
            .replace(cancelled.clone())
        {
            previous.store(true, std::sync::atomic::Ordering::Release);
        }
        thread::spawn(move || {
            let t = Tools::detect();
            let ready = t.ready();
            me.inner.lock().unwrap().tools = t;
            (me.repaint)();
            if ready {
                for c in conns.into_iter().filter(|c| c.automount) {
                    me.connect_with(c, Some(cancelled.as_ref()));
                }
            }
        });
    }

    pub fn cancel_startup(&self) {
        if let Some(cancelled) = &self.inner.lock().unwrap().startup {
            cancelled.store(true, std::sync::atomic::Ordering::Release);
        }
    }

    pub fn pause_configuration(&self) -> Result<(), String> {
        self.inner.lock().unwrap().pause_configuration()
    }

    pub fn resume_connections(&self) {
        let mut inner = self.inner.lock().unwrap();
        if inner.connections.load(std::sync::atomic::Ordering::Acquire) {
            inner.connections = Arc::new(AtomicBool::new(false));
        }
    }

    pub fn connect(&self, conn: Conn) {
        self.connect_with(conn, None);
    }

    fn connect_with(&self, conn: Conn, cancelled: Option<&AtomicBool>) {
        let epoch = {
            let mut g = self.inner.lock().unwrap();
            let Some(epoch) = g.begin_connect(&conn.id, cancelled) else {
                return;
            };
            epoch
        };
        (self.repaint)();
        let me = self.clone();
        thread::spawn(move || {
            let r = me.mount(&conn, &epoch);
            if let Err(e) = r {
                let mut inner = me.inner.lock().unwrap();
                if Arc::ptr_eq(&inner.connections, &epoch)
                    && !epoch.load(std::sync::atomic::Ordering::Acquire)
                {
                    inner.status.insert(conn.id.clone(), Status::Error(e));
                    drop(inner);
                    (me.repaint)();
                } else {
                    eprintln!("Retired cloud connection returned: {e}");
                }
            }
        });
    }

    fn mount(&self, conn: &Conn, cancelled: &AtomicBool) -> Result<(), String> {
        let _configuration =
            lucis_rover_platform::credentials::StoreLock::acquire(Duration::from_secs(30))
                .map_err(|error| format!("Couldn't serialize cloud mount preparation: {error}"))?;
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(());
        }
        let tools = Tools::detect();
        self.inner.lock().unwrap().tools = tools.clone();
        if tools.rclone.is_none() {
            return Err("rclone isn't installed.".into());
        }
        if !tools.winfsp {
            return Err(
                "WinFsp isn't installed; it's needed to show the connection as a drive.".into(),
            );
        }
        let rc = Rc::open()?;
        let letter = match conn.letter {
            Some(l) => {
                let l = l.to_ascii_uppercase();
                if !crate::network::free_letters().contains(&l) {
                    return Err(format!("Drive {l}: is already in use."));
                }
                l
            }
            None => *crate::network::free_letters()
                .first()
                .ok_or("No drive letter is free.")?,
        };
        let vol: String = conn
            .name
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || " -_.".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let cache = AppDirs::discover()
            .data
            .map(|d| d.join("cloud-cache"))
            .unwrap_or_else(std::env::temp_dir);
        let mut cmd = rc.cmd();
        cmd.arg("mount")
            .arg(conn.remote())
            .arg(format!("{letter}:"))
            .arg("--network-mode")
            .arg("--volname")
            .arg(format!(r"\\cloud\{}", vol.trim()))
            .args(["--vfs-cache-mode", "full", "--dir-cache-time", "30s"])
            .args(["--log-level", "NOTICE"])
            .arg("--cache-dir")
            .arg(cache);
        if conn.read_only {
            cmd.arg("--read-only");
        }
        if cancelled.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(());
        }
        cmd.creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Couldn't start rclone: {e}"))?;
        self.add_to_job(&child);
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(mut err) = child.stderr.take() {
            let log = log.clone();
            thread::spawn(move || {
                let mut b = [0u8; 4096];
                while let Ok(n) = err.read(&mut b) {
                    if n == 0 {
                        break;
                    }
                    let mut l = log.lock().unwrap();
                    l.push_str(&String::from_utf8_lossy(&b[..n]));
                    if l.len() > 16_384 {
                        let cut = l.len() - 8_192;
                        let cut = (cut..l.len()).find(|&i| l.is_char_boundary(i)).unwrap_or(0);
                        l.drain(..cut);
                    }
                }
            });
        }
        let root = PathBuf::from(format!("{letter}:\\"));
        let started = Instant::now();
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                thread::sleep(Duration::from_millis(100));
                return Err(clean_error(&log.lock().unwrap()));
            }
            if root.exists() {
                break;
            }
            if started.elapsed() > Duration::from_secs(45) {
                let stop_error = child.kill().err();
                if let Err(error) = child.wait() {
                    let mut inner = self.inner.lock().unwrap();
                    inner.mounts.insert(conn.id.clone(), Mount { child, log });
                    inner.status.insert(conn.id.clone(), Status::Error(
                        format!("Mount startup timed out and process exit is unconfirmed: {error}. Disconnect it before changing configuration.")
                    ));
                    return Err(format!(
                        "The drive did not appear; its process is retained because exit is unconfirmed: {error}"
                    ));
                }
                return Err(match stop_error {
                    Some(error) => format!(
                        "The drive did not appear in time. The process has exited, but stopping it reported: {error}"
                    ),
                    None => "The drive didn't appear in time.".into(),
                });
            }
            thread::sleep(Duration::from_millis(250));
        }
        {
            let mut g = self.inner.lock().unwrap();
            g.mounts.insert(conn.id.clone(), Mount { child, log });
            g.status.insert(conn.id.clone(), Status::On(letter));
        }
        (self.repaint)();
        self.watch(conn.id.clone());
        Ok(())
    }

    /// Notices a mount that stops by itself (network gone, killed…).
    fn watch(&self, id: String) {
        let me = self.clone();
        thread::spawn(move || {
            loop {
                thread::sleep(Duration::from_secs(1));
                let mut g = me.inner.lock().unwrap();
                let Some(m) = g.mounts.get_mut(&id) else {
                    return;
                };
                if let Ok(Some(_)) = m.child.try_wait() {
                    let msg = clean_error(&m.log.lock().unwrap());
                    g.mounts.remove(&id);
                    g.status
                        .insert(id.clone(), Status::Error(format!("Disconnected: {msg}")));
                    drop(g);
                    (me.repaint)();
                    return;
                }
            }
        });
    }

    fn add_to_job(&self, child: &Child) {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            System::JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject,
            },
        };
        let mut g = self.inner.lock().unwrap();
        let job = match g.job {
            Some(j) => HANDLE(j as *mut _),
            None => unsafe {
                let Ok(j) = CreateJobObjectW(None, None) else {
                    return;
                };
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    j,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of_val(&info) as u32,
                );
                g.job = Some(j.0 as isize);
                j
            },
        };
        let h = HANDLE(child.as_raw_handle());
        unsafe {
            let _ = AssignProcessToJobObject(job, h);
        }
    }

    pub fn disconnect(&self, id: &str) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        let result = if let Some(mount) = inner.mounts.get_mut(id) {
            let stop_error = mount.child.kill().err();
            match mount.child.wait() {
                Ok(_) => {
                    inner.mounts.remove(id);
                    inner.status.insert(id.to_owned(), Status::Off);
                    stop_error.map_or(Ok(()), |error| {
                        Err(format!(
                            "The cloud process exited, but stopping it reported: {error}"
                        ))
                    })
                }
                Err(error) => {
                    let error = format!(
                        "Cloud process exit is unconfirmed: {error}. Its ownership and cache were retained; configuration changes remain blocked."
                    );
                    inner
                        .status
                        .insert(id.to_owned(), Status::Error(error.clone()));
                    Err(error)
                }
            }
        } else {
            inner.status.insert(id.to_owned(), Status::Off);
            Ok(())
        };
        drop(inner);
        (self.repaint)();
        result
    }

    pub fn shutdown(&self) {
        let ids: Vec<String> = self.inner.lock().unwrap().mounts.keys().cloned().collect();
        for id in ids {
            if let Err(error) = self.disconnect(&id) {
                eprintln!("Cloud shutdown: {error}");
            }
        }
    }

    /// Installs the missing tools with winget (WinFsp asks for administrator rights).
    pub fn install(&self, pkgs: Vec<&'static str>) -> Arc<Task> {
        let task = Arc::new(Task::default());
        let t = task.clone();
        let me = self.clone();
        thread::spawn(move || {
            let mut r = Ok(());
            for p in pkgs {
                t.set(&format!(
                    "Installing {}…{}",
                    if p == RCLONE_PKG { "rclone" } else { "WinFsp" },
                    if p == WINFSP_PKG {
                        " Windows will ask for permission."
                    } else {
                        ""
                    }
                ));
                let mut c = Command::new("winget");
                c.args(["install", "-e", "--id", p, "--silent"])
                    .args(["--accept-package-agreements", "--accept-source-agreements"])
                    .arg("--disable-interactivity");
                if let Err(e) = run(c, Duration::from_secs(900), Some(&t.cancel)) {
                    r = Err(if e.starts_with("Couldn't start") {
                        "winget isn't available. Install rclone and WinFsp from rclone.org and winfsp.dev.".into()
                    } else {
                        e
                    });
                    break;
                }
            }
            let tools = Tools::detect();
            if r.is_ok() && !tools.ready() {
                r = Err(
                    "The install finished, but the tools weren't found. Try restarting the app."
                        .into(),
                );
            }
            me.inner.lock().unwrap().tools = tools;
            *t.done.lock().unwrap() = Some(r);
            (me.repaint)();
        });
        task
    }
}

impl Cloud {
    pub fn inspect_change(
        &self,
        change: &Change,
        cancel: &AtomicBool,
    ) -> Result<Option<Inspection>, String> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(None);
        }
        let (mut rc, _reader) = Rc::existing()?;
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            return Ok(None);
        }
        backend::inspect(&mut rc, change, cancel).map(Some)
    }

    pub fn perform_change(
        &self,
        change: &Change,
        secrets: &BTreeMap<String, String>,
        sign_in: bool,
        cancel: &AtomicBool,
        progress: &impl Fn(&str),
        receipt: &impl Fn(Receipt) -> Result<(), String>,
    ) -> Result<(), String> {
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            receipt(Receipt::Unchanged)?;
            return Err("The cloud request was cancelled before starting backend work.".into());
        }
        let _writer = match self.configuration_lease() {
            Ok(writer) => writer,
            Err(error) => {
                receipt(Receipt::Unchanged)?;
                return Err(error);
            }
        };
        if cancel.load(std::sync::atomic::Ordering::Acquire) {
            receipt(Receipt::Unchanged)?;
            return Err("The cloud request was cancelled before starting backend work.".into());
        }
        progress("Preparing encrypted cloud configuration...");
        let mut rc = Rc::open()?;
        match change {
            Change::Save {
                previous,
                connection,
            } => backend::save(
                &mut rc,
                backend::Save {
                    connection,
                    previous: previous.as_ref(),
                    secrets,
                    sign_in,
                    cancel,
                },
                progress,
                receipt,
            ),
            Change::Remove { connection } => backend::remove(&mut rc, connection, receipt),
        }
    }
}

/// A connection's drive root while it's mounted.
pub fn drive_root(letter: char) -> PathBuf {
    PathBuf::from(format!("{letter}:\\"))
}

/// Is this path on a drive one of our connections has mounted?
pub fn letter_of(p: &Path) -> Option<char> {
    let s = p.to_str()?;
    let b = s.as_bytes();
    (b.len() >= 2 && b[1] == b':').then(|| (b[0] as char).to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_pause_retires_hidden_connection_preparation_and_cannot_revive_old_requests() {
        use std::sync::atomic::Ordering;

        let service = Cloud::default();
        let startup = Arc::new(AtomicBool::new(false));
        let old_request = {
            let mut inner = service.inner.lock().unwrap();
            inner.startup = Some(startup.clone());
            let request = inner.begin_connect("owned", Some(&startup)).unwrap();
            // Cancel has hidden the row, but preparation has not returned yet.
            inner.status.insert("owned".into(), Status::Off);
            request
        };
        service.pause_configuration().unwrap();
        assert!(old_request.load(Ordering::Acquire));
        assert!(startup.load(Ordering::Acquire));
        assert!(
            service
                .inner
                .lock()
                .unwrap()
                .begin_connect("other", None)
                .is_none()
        );
        service.resume_connections();
        let mut inner = service.inner.lock().unwrap();
        assert!(inner.begin_connect("owned", Some(&startup)).is_none());
        let new_request = inner.begin_connect("owned", None).unwrap();
        assert!(!Arc::ptr_eq(&old_request, &new_request));
        assert!(old_request.load(Ordering::Acquire));
        assert!(!new_request.load(Ordering::Acquire));
    }

    #[test]
    fn configuration_admission_does_not_cancel_connecting_or_connected_drives() {
        use std::sync::atomic::Ordering;

        for status in [Status::Connecting, Status::On('Z')] {
            let mut inner = Inner::default();
            inner.status.insert("owned".into(), status.clone());
            assert!(inner.pause_configuration().is_err());
            assert_eq!(inner.status.get("owned"), Some(&status));
            assert!(!inner.connections.load(Ordering::Acquire));
        }
    }

    fn vals(p: &[(&str, &str)]) -> BTreeMap<String, String> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn connection_ids_report_randomness_failure_and_retry_collisions_without_an_infinite_loop() {
        let taken = [Conn {
            id: "mp010203".into(),
            name: "Fixture".into(),
            kind: Kind::Sftp,
            values: BTreeMap::new(),
            root: String::new(),
            letter: None,
            automount: false,
            read_only: false,
        }];
        assert!(
            new_id_with(&taken, || Err(std::io::Error::other(
                "injected RNG failure"
            )))
            .unwrap_err()
            .contains("securely generate")
        );
        let mut candidates = [[1, 2, 3], [4, 5, 6]].into_iter();
        assert_eq!(
            new_id_with(&taken, || Ok(candidates.next().unwrap())).unwrap(),
            "mp040506"
        );
        assert!(
            new_id_with(&taken, || Ok([1, 2, 3]))
                .unwrap_err()
                .contains("unused")
        );
    }

    #[test]
    fn pairs_map_ftp_tls_and_skip_empty_secrets() {
        let v = vals(&[
            ("host", "h"),
            ("user", "u"),
            ("tls", "implicit"),
            ("pass", ""),
        ]);
        let p = config_pairs(Kind::Ftp, &v, false);
        assert!(p.contains(&"host=h".into()));
        assert!(p.contains(&"tls=true".into()));
        assert!(p.contains(&"explicit_tls=false".into()));
        assert!(p.contains(&"no_check_certificate=false".into()));
        assert!(!p.iter().any(|s| s.starts_with("pass=")));
        assert!(!p.iter().any(|s| s.starts_with("port=")));
        // Updates clear emptied non-secret fields but keep secrets.
        let p = config_pairs(Kind::Ftp, &v, true);
        assert!(p.contains(&"port=".into()));
        assert!(!p.iter().any(|s| s.starts_with("pass=")));
        assert!(config_pairs(Kind::Drive, &v, false).contains(&"scope=drive".into()));
    }

    #[test]
    fn validation() {
        let ok = vals(&[("host", "h"), ("port", "22")]);
        assert!(validate(Kind::Sftp, "x", &ok, "", false).is_ok());
        assert!(validate(Kind::Sftp, " ", &ok, "", false).is_err());
        assert!(validate(Kind::Sftp, "x", &vals(&[("port", "22")]), "", false).is_err());
        assert!(
            validate(
                Kind::Sftp,
                "x",
                &vals(&[("host", "h"), ("port", "0")]),
                "",
                false
            )
            .is_err()
        );
        let s3 = vals(&[("access_key_id", "a")]);
        assert!(validate(Kind::S3, "x", &s3, "bucket", false).is_err()); // secret needed when new
        assert!(validate(Kind::S3, "x", &s3, "bucket", true).is_ok());
        assert!(validate(Kind::S3, "x", &s3, "", true).is_err());
        assert!(
            validate(
                Kind::WebDav,
                "x",
                &vals(&[("url", "dav.example")]),
                "",
                false
            )
            .is_err()
        );
    }

    #[test]
    fn errors_are_cleaned() {
        let log = "2026/12/05 08:41:18 NOTICE: Config file not found\n2026/12/05 08:41:19 CRITICAL: Failed to create file system for \"mp1:\": couldn't connect SSH: dial tcp: connection refused\n";
        assert_eq!(
            clean_error(log),
            "couldn't connect SSH: dial tcp: connection refused"
        );
        assert_eq!(clean_error(""), "rclone stopped without saying why.");
    }

    #[test]
    fn log_timestamp_removal_preserves_utf8_and_rejects_non_timestamps() {
        let not_a_timestamp = "2026/12/05 \u{1f600}\u{1f600}\u{1f600} failed";
        assert_eq!(clean_error(not_a_timestamp), not_a_timestamp);
        assert_eq!(
            clean_error("2026/12/05 08:41:19 ERROR: \u{63a5}\u{7d9a} failed \u{1f600}"),
            "\u{63a5}\u{7d9a} failed \u{1f600}"
        );
        assert_eq!(
            clean_error("abcd/ef/gh ij:kl:mn failed"),
            "abcd/ef/gh ij:kl:mn failed"
        );
    }

    #[test]
    fn authorization_tokens_parse() {
        let out = "Paste the following into your remote machine --->\n{\"access_token\":\"a\",\"expiry\":\"x\"}\n<---End paste\n";
        assert_eq!(
            parse_token(out).unwrap(),
            "{\"access_token\":\"a\",\"expiry\":\"x\"}"
        );
    }

    #[test]
    fn summaries() {
        let c = Conn {
            id: "mp1".into(),
            name: "Box".into(),
            kind: Kind::Sftp,
            values: vals(&[("host", "pi.local"), ("user", "me")]),
            root: "/srv".into(),
            letter: None,
            automount: true,
            read_only: false,
        };
        assert_eq!(c.summary(), "sftp://me@pi.local › /srv");
        assert_eq!(c.remote(), "mp1:/srv");
    }
}
