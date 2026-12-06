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
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};

use crate::session::Session;

pub const FILE: &str = "cloud.json";
const CONF: &str = "cloud-rclone.conf";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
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

#[derive(Debug, Default, Serialize, Deserialize)]
struct CloudFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    conns: Vec<Conn>,
}

pub fn load() -> Vec<Conn> {
    Session::read_config(FILE)
        .and_then(|s| serde_json::from_str::<CloudFile>(&s).ok())
        .map(|f| f.conns)
        .unwrap_or_default()
}

pub fn save(conns: &[Conn]) -> std::io::Result<()> {
    let file = CloudFile {
        version: 1,
        conns: conns.to_vec(),
    };
    Session::write_config(
        FILE,
        &serde_json::to_string_pretty(&file).unwrap_or_default(),
    )
}

/// A fresh rclone remote name.
pub fn new_id(taken: &[Conn]) -> String {
    loop {
        let r = random_bytes::<3>();
        let id = format!("mp{}", hex(&r));
        if !taken.iter().any(|c| c.id == id) {
            return id;
        }
    }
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
            if s.len() > 20 && s.as_bytes()[4] == b'/' && s.as_bytes()[10] == b' ' {
                s = s[20..].trim_start();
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

fn random_bytes<const N: usize>() -> [u8; N] {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut b = [0u8; N];
    let st = unsafe { BCryptGenRandom(None, &mut b, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if st.is_err() {
        // Never expected; fall back to the clock so ids still differ.
        let n = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        for (i, x) in b.iter_mut().enumerate() {
            *x = (n >> ((i % 16) * 8)) as u8 ^ i as u8;
        }
    }
    b
}

/// Windows Credential Manager (generic credentials).
mod cred {
    use windows::{
        Win32::Security::Credentials::{
            CRED_FLAGS, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW,
            CredFree, CredReadW, CredWriteW,
        },
        core::{PCWSTR, PWSTR},
    };

    pub fn delete(target: &str) {
        let t = wide(target);
        let _ = unsafe { CredDeleteW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    pub fn read(target: &str) -> Option<String> {
        let t = wide(target);
        let mut p: *mut CREDENTIALW = std::ptr::null_mut();
        unsafe {
            CredReadW(PCWSTR(t.as_ptr()), CRED_TYPE_GENERIC, None, &mut p).ok()?;
            let c = &*p;
            let bytes = std::slice::from_raw_parts(c.CredentialBlob, c.CredentialBlobSize as usize)
                .to_vec();
            CredFree(p as *const _);
            String::from_utf8(bytes).ok()
        }
    }

    pub fn write(target: &str, secret: &str) -> Result<(), String> {
        let mut t = wide(target);
        let mut user = wide("LucisRover");
        let mut blob = secret.as_bytes().to_vec();
        let c = CREDENTIALW {
            Flags: CRED_FLAGS(0),
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(t.as_mut_ptr()),
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            UserName: PWSTR(user.as_mut_ptr()),
            ..Default::default()
        };
        unsafe { CredWriteW(&c, 0) }.map_err(|e| e.message())
    }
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
    if let Some(p) = crate::components::bundled("rclone.exe") {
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
    /// Finds rclone, gets (or makes) the config key, and makes sure the config file exists and
    /// is encrypted.
    fn open() -> Result<Self, String> {
        let exe = find_rclone().ok_or("rclone isn't installed.")?;
        let dir = Session::dir().ok_or("There's no settings folder.")?;
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let conf = dir.join(CONF);
        let target = cred_target();
        let key = match cred::read(&target).or_else(|| legacy_key(&target)) {
            Some(k) if !k.is_empty() => k,
            _ => {
                if conf.exists() {
                    // Encrypted with a key we no longer have: start over.
                    let _ = std::fs::rename(&conf, dir.join(format!("{CONF}.unreadable")));
                }
                let k = hex(&random_bytes::<32>());
                cred::write(&target, &k)?;
                k
            }
        };
        let rc = Self { exe, conf, key };
        rc.ensure_encrypted()?;
        Ok(rc)
    }

    fn ensure_encrypted(&self) -> Result<(), String> {
        let head = std::fs::read(&self.conf).unwrap_or_default();
        if head.starts_with(b"# Encrypted rclone configuration File") {
            return Ok(());
        }
        if !self.conf.exists() {
            std::fs::write(&self.conf, b"").map_err(|e| e.to_string())?;
        }
        let mut cmd = Command::new(&self.exe);
        cmd.arg("--config")
            .arg(&self.conf)
            .args(["config", "encryption", "set"])
            .args(["--password-command", "cmd /c echo %MP_NEWKEY%"])
            .env("MP_NEWKEY", &self.key)
            .env_remove("RCLONE_CONFIG_PASS");
        run(cmd, Duration::from_secs(30), None).map(|_| ())
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(&self.exe);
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

    /// Runs `config create/update … --non-interactive` and answers any follow-up questions
    /// with their defaults (e.g. OneDrive's drive choice).
    fn configure(&self, mut args: Vec<String>, id: &str) -> Result<(), String> {
        args.push("--non-interactive".into());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let mut out = self.run(&refs, 120, None)?;
        for _ in 0..12 {
            let Some(q) = parse_question(&out) else {
                return Ok(());
            };
            if !q.error.is_empty() {
                return Err(q.error);
            }
            if q.state.is_empty() {
                return Ok(());
            }
            out = self.run(
                &[
                    "config",
                    "update",
                    id,
                    "--continue",
                    "--state",
                    &q.state,
                    "--result",
                    &q.answer,
                    "--non-interactive",
                ],
                120,
                None,
            )?;
        }
        Err("rclone kept asking questions; try again.".into())
    }
}

/// The config key saved under the app's old name ("myProject"); moved to `target` on first use.
fn legacy_key(target: &str) -> Option<String> {
    let old = target.replacen(CRED_TARGET, "myProject/cloud-config-key", 1);
    let key = cred::read(&old).filter(|k| !k.is_empty())?;
    cred::write(target, &key).ok()?;
    cred::delete(&old);
    Some(key)
}

fn cred_target() -> String {
    // Tests use their own settings folder; give them their own key too.
    match std::env::var("LUCIS_ROVER_CONFIG_DIR") {
        Ok(d) => format!("{CRED_TARGET}/{d}"),
        Err(_) => CRED_TARGET.into(),
    }
}

struct Question {
    state: String,
    answer: String,
    error: String,
}

fn parse_question(out: &str) -> Option<Question> {
    let start = out.find('{')?;
    let v: serde_json::Value = serde_json::from_str(out[start..].trim()).ok()?;
    let s =
        |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_owned();
    let opt = v.get("Option").cloned().unwrap_or_default();
    let name = s(&opt, "Name");
    let answer = if name == "config_refresh_token" {
        "false".to_owned()
    } else {
        let d = s(&opt, "DefaultStr");
        if d.is_empty() {
            opt.get("Examples")
                .and_then(|e| e.get(0))
                .map(|e| s(e, "Value"))
                .unwrap_or_default()
        } else {
            d
        }
    };
    Some(Question {
        state: s(&v, "State"),
        answer,
        error: s(&v, "Error"),
    })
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

/// Runs a command without a console window, with a timeout and an optional cancel flag.
fn run(mut cmd: Command, timeout: Duration, cancel: Option<&AtomicBool>) -> Result<String, String> {
    cmd.creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("Couldn't start rclone: {e}"))?;
    let drain = |r: Option<Box<dyn Read + Send>>| {
        thread::spawn(move || {
            let mut s = String::new();
            if let Some(mut r) = r {
                let mut b = Vec::new();
                let _ = r.read_to_end(&mut b);
                s = String::from_utf8_lossy(&b).into_owned();
            }
            s
        })
    };
    let out = drain(child.stdout.take().map(|r| Box::new(r) as _));
    let err = drain(child.stderr.take().map(|r| Box::new(r) as _));
    let started = Instant::now();
    let status = loop {
        if let Ok(Some(st)) = child.try_wait() {
            break Some(st);
        }
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled.".into());
        }
        if started.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        thread::sleep(Duration::from_millis(100));
    };
    let out = out.join().unwrap_or_default();
    let err = err.join().unwrap_or_default();
    match status {
        Some(st) if st.success() => Ok(out),
        Some(_) => Err(clean_error(if err.trim().is_empty() { &out } else { &err })),
        None => Err("The server didn't answer in time.".into()),
    }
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
        thread::spawn(move || {
            let t = Tools::detect();
            let ready = t.ready();
            me.inner.lock().unwrap().tools = t;
            (me.repaint)();
            if ready {
                for c in conns.into_iter().filter(|c| c.automount) {
                    me.connect(c);
                }
            }
        });
    }

    fn set(&self, id: &str, s: Status) {
        self.inner.lock().unwrap().status.insert(id.to_owned(), s);
        (self.repaint)();
    }

    pub fn connect(&self, conn: Conn) {
        {
            let mut g = self.inner.lock().unwrap();
            if matches!(
                g.status.get(&conn.id),
                Some(Status::Connecting | Status::On(_))
            ) {
                return;
            }
            g.status.insert(conn.id.clone(), Status::Connecting);
        }
        (self.repaint)();
        let me = self.clone();
        thread::spawn(move || {
            let r = me.mount(&conn);
            if let Err(e) = r {
                me.set(&conn.id, Status::Error(e));
            }
        });
    }

    fn mount(&self, conn: &Conn) -> Result<(), String> {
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
        let cache = Session::dir()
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
                let _ = child.kill();
                return Err("The drive didn't appear in time.".into());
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

    pub fn disconnect(&self, id: &str) {
        let m = {
            let mut g = self.inner.lock().unwrap();
            g.status.insert(id.to_owned(), Status::Off);
            g.mounts.remove(id)
        };
        if let Some(mut m) = m {
            let _ = m.child.kill();
            let _ = m.child.wait();
        }
        (self.repaint)();
    }

    pub fn shutdown(&self) {
        let ids: Vec<String> = self.inner.lock().unwrap().mounts.keys().cloned().collect();
        for id in ids {
            self.disconnect(&id);
        }
    }

    /// Creates or updates the rclone remote (signing in through the browser for OAuth
    /// providers when `sign_in`), then checks that it can list the folder. A new remote that
    /// fails the check is removed again.
    pub fn save(
        &self,
        conn: Conn,
        secrets: BTreeMap<String, String>,
        is_new: bool,
        sign_in: bool,
    ) -> Arc<Task> {
        let task = Arc::new(Task::default());
        let t = task.clone();
        let repaint = self.repaint.clone();
        thread::spawn(move || {
            let r = save_remote(&conn, &secrets, is_new, sign_in, &t);
            *t.done.lock().unwrap() = Some(r);
            repaint();
        });
        task
    }

    pub fn remove(&self, id: &str) {
        self.disconnect(id);
        self.inner.lock().unwrap().status.remove(id);
        let id = id.to_owned();
        thread::spawn(move || {
            if let Ok(rc) = Rc::open() {
                let _ = rc.run(&["config", "delete", &id], 30, None);
            }
        });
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

fn save_remote(
    conn: &Conn,
    secrets: &BTreeMap<String, String>,
    is_new: bool,
    sign_in: bool,
    task: &Task,
) -> Result<(), String> {
    task.set("Preparing…");
    let rc = Rc::open()?;
    let mut all = conn.values.clone();
    all.extend(secrets.iter().map(|(k, v)| (k.clone(), v.clone())));
    let mut pairs = config_pairs(conn.kind, &all, !is_new);
    if conn.kind.oauth() && (is_new || sign_in) {
        task.set(&format!(
            "Sign in to {} in your browser, then come back here.",
            conn.kind.label()
        ));
        let mut args = vec!["authorize", conn.kind.rclone_type()];
        if std::env::var_os("LUCIS_ROVER_NO_BROWSER").is_some() {
            args.push("--auth-no-open-browser");
        }
        let out = rc.run(&args, 600, Some(&task.cancel))?;
        let token = parse_token(&out).ok_or("Signing in didn't give rclone a token.")?;
        pairs.push(format!("token={token}"));
    }
    task.set("Saving…");
    let mut args: Vec<String> = if is_new {
        vec![
            "config".into(),
            "create".into(),
            conn.id.clone(),
            conn.kind.rclone_type().into(),
        ]
    } else {
        vec!["config".into(), "update".into(), conn.id.clone()]
    };
    args.extend(pairs);
    args.push("--obscure".into());
    rc.configure(args, &conn.id)?;
    task.set("Checking the connection…");
    let remote = conn.remote();
    let check = rc.run(
        &[
            "lsjson",
            "--max-depth",
            "1",
            "--dirs-only",
            "--contimeout",
            "15s",
            "--timeout",
            "20s",
            "--retries",
            "1",
            "--low-level-retries",
            "1",
            &remote,
        ],
        60,
        Some(&task.cancel),
    );
    if let Err(e) = check {
        if is_new {
            let _ = rc.run(&["config", "delete", &conn.id], 30, None);
        }
        return Err(e);
    }
    Ok(())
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

    fn vals(p: &[(&str, &str)]) -> BTreeMap<String, String> {
        p.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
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
    fn questions_and_tokens_parse() {
        let q = parse_question(
            "{\"State\":\"*oauth-confirm,choose_type,,\",\"Option\":{\"Name\":\"config_refresh_token\",\"DefaultStr\":\"true\"},\"Error\":\"\"}",
        )
        .unwrap();
        assert_eq!(
            (q.state.as_str(), q.answer.as_str()),
            ("*oauth-confirm,choose_type,,", "false")
        );
        let q = parse_question("{\"State\":\"s\",\"Option\":{\"Name\":\"drive\",\"DefaultStr\":\"\",\"Examples\":[{\"Value\":\"abc\"}]},\"Error\":\"\"}").unwrap();
        assert_eq!(q.answer, "abc");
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
