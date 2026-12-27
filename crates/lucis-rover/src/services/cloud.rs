//! Cloud and remote drives (SFTP, FTP, WebDAV, S3, Google Drive, OneDrive, Dropbox), mounted as
//! drive letters by rclone + WinFsp so every feature of the app (and every other program) works
//! on them.
//!
//! Connection settings without secrets live in `cloud.json`. Everything rclone needs (passwords,
//! keys, OAuth tokens) lives in `cloud-rclone.conf`, an rclone config encrypted with a random key
//! kept in Windows Credential Manager. Mounts are child processes in a kill-on-close job object,
//! so they end with the app.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::AtomicBool,
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::platform::dirs::AppDirs;
mod access;
mod backend;
mod command;
mod config;
mod discovery;
mod metadata;
mod mounts;
mod protocol;

pub use access::Cloud;
pub use backend::Inspection;
use command::{mutate as run_mutation, read as run};
pub(crate) use discovery::Discovery;
pub use metadata::{
    Change, ChangeRecord, Metadata, Receipt, RecoveryReview, SnapshotChoice, load, settings_file,
    start_over,
};
pub(crate) use metadata::{ResolutionWork, SnapshotResolution};
pub(crate) use mounts::{Mounts, stop_left_running};

pub const FILE: &str = "cloud.json";
const CONF: &str = "cloud-rclone.conf";
const CRED_TARGET: &str = "LucisRover/cloud-config-key";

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
    /// `None` = the first free letter from Z down. Ignored when `folder` is set.
    #[serde(default)]
    pub letter: Option<char>,
    /// Mount at this folder (which must not exist yet) instead of a drive letter.
    #[serde(
        default,
        with = "lucis_rover_core::path_serde::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub folder: Option<PathBuf>,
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
    config_pairs(kind, values, false)?;
    Ok(())
}

pub(crate) fn configuration_value<'a>(key: &str, value: &'a str) -> &'a str {
    if key == "key_file" {
        value
    } else {
        value.trim()
    }
}

/// `key=value` arguments for `rclone config create/update`.
fn config_pairs(
    kind: Kind,
    values: &BTreeMap<String, String>,
    update: bool,
) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let get = |k: &str| {
        values
            .get(k)
            .map(|s| configuration_value(k, s))
            .unwrap_or("")
    };
    for fd in kind.fields() {
        let v = get(fd.key);
        let native;
        let v = if fd.key == "key_file" && !v.is_empty() {
            if v.starts_with('~') || v.contains('$') || v.contains("%(") || v.contains(['\r', '\n'])
            {
                return Err("rclone expands tilde/dollar expressions and INI references in private-key paths. Use an explicit path without those expressions or newlines; literal expression names are unsupported and no backend request was started.".into());
            }
            native = config::external_path(Path::new(v), "the SFTP private-key path")?;
            // Ordinary relative records keep their existing backend spelling.
            if Path::new(v).is_absolute()
                || matches!(native.components().next(), Some(std::path::Component::Prefix(prefix)) if prefix.kind().is_verbatim())
            {
                native
                    .to_str()
                    .ok_or("rclone requires a Unicode private-key path.")?
            } else {
                v
            }
        } else {
            v
        };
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
    Ok(out)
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
    lucis_rover_platform::desktop::winfsp_dir_from_registry()
}

/// Finds rclone.exe: `LUCIS_ROVER_RCLONE`, the copy shipped in the app's `tools` folder, PATH, then where winget/scoop/choco put it (an install
/// made while the app runs isn't on this process's PATH yet).
pub fn find_rclone() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LUCIS_ROVER_RCLONE") {
        return Some(PathBuf::from(p))
            .filter(|p| lucis_rover_ops::osfs::metadata(p).is_ok_and(|metadata| metadata.is_file()))
            .map(|p| lucis_rover_ops::osfs::os_path(&p).into_owned());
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
    cands
        .into_iter()
        .find(|p| lucis_rover_ops::osfs::metadata(p).is_ok_and(|metadata| metadata.is_file()))
        .map(|p| lucis_rover_ops::osfs::os_path(&p).into_owned())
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
        let exe = config::external_path(
            &find_rclone().ok_or("rclone isn't installed.")?,
            "the rclone executable path",
        )?;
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
        let exe = config::external_path(
            &find_rclone().ok_or("rclone isn't installed.")?,
            "the rclone executable path",
        )?;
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
    Disconnecting,
    Draining {
        queued: u64,
        uploading: u64,
    },
    /// Mounted; the drive root (`Z:\\`) or the mount folder.
    On(PathBuf),
    Error(String),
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
        if let Change::Save { connection, .. } = change
            && let Err(error) = config_pairs(connection.kind, &connection.values, false)
        {
            receipt(Receipt::Unchanged)?;
            return Err(error);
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
        let mut rc = backend::before_write(Rc::open(), receipt)?;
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

/// Where a new connection named `name` is mounted by default: a folder under
/// `%USERPROFILE%\Cloud drives`, like OneDrive's own folder.
pub fn default_folder(name: &str) -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").filter(|home| !home.is_empty())?;
    let clean: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim_end_matches(['.', ' ']);
    let clean = if clean.is_empty() {
        "Cloud drive"
    } else {
        clean
    };
    Some(PathBuf::from(home).join("Cloud drives").join(clean))
}

/// How a mount root reads in the UI: `Z:` for a drive, else the folder path.
pub fn root_label(root: &Path) -> String {
    match (letter_of(root), root.components().count()) {
        (Some(letter), 1 | 2) => format!("{letter}:"),
        _ => root.display().to_string(),
    }
}

/// Whether `path` is the mount root or inside it (Windows paths compare without case).
pub fn is_under(path: &Path, root: &Path) -> bool {
    let mut path = path.components();
    root.components().all(|r| {
        path.next().is_some_and(|p| {
            p.as_os_str().to_string_lossy().to_lowercase()
                == r.as_os_str().to_string_lossy().to_lowercase()
        })
    })
}

/// Is this path on a drive one of our connections has mounted?
pub fn letter_of(p: &Path) -> Option<char> {
    match p.components().next()? {
        std::path::Component::Prefix(prefix) => match prefix.kind() {
            std::path::Prefix::Disk(drive) | std::path::Prefix::VerbatimDisk(drive) => {
                Some(char::from(drive).to_ascii_uppercase())
            }
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configuration_pause_waits_for_retained_preparation_and_cannot_revive_old_startup() {
        use std::sync::atomic::Ordering;

        let service = Cloud::default();
        let startup = service.begin_startup().unwrap();
        let old_request = service
            .acquire_mount("owned", Some(startup.clone()))
            .unwrap();
        assert!(service.pause_configuration().is_err());
        assert!(!old_request.cancelled());
        drop(old_request);
        service.pause_configuration().unwrap();
        assert!(startup.load(Ordering::Acquire));
        assert!(service.acquire_mount("other", None).is_err());
        service.resume_connections().unwrap();
        assert!(service.acquire_mount("owned", Some(startup)).is_err());
        assert!(!service.acquire_mount("owned", None).unwrap().cancelled());
    }

    #[test]
    fn configuration_admission_does_not_cancel_connecting_or_connected_drives() {
        for letter in [None, Some('Z')] {
            let service = Cloud::default();
            let request = service.acquire_mount("owned", None).unwrap();
            if let Some(letter) = letter {
                assert_eq!(request.reserve_letter(&[letter]).unwrap(), letter);
            }
            assert!(service.pause_configuration().is_err());
            assert!(!request.cancelled());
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
            folder: None,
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
        let p = config_pairs(Kind::Ftp, &v, false).unwrap();
        assert!(p.contains(&"host=h".into()));
        assert!(p.contains(&"tls=true".into()));
        assert!(p.contains(&"explicit_tls=false".into()));
        assert!(p.contains(&"no_check_certificate=false".into()));
        assert!(!p.iter().any(|s| s.starts_with("pass=")));
        assert!(!p.iter().any(|s| s.starts_with("port=")));
        // Updates clear emptied non-secret fields but keep secrets.
        let p = config_pairs(Kind::Ftp, &v, true).unwrap();
        assert!(p.contains(&"port=".into()));
        assert!(!p.iter().any(|s| s.starts_with("pass=")));
        assert!(
            config_pairs(Kind::Drive, &v, false)
                .unwrap()
                .contains(&"scope=drive".into())
        );
    }

    #[test]
    fn native_cloud_private_key_path_preserves_literal_spaces() {
        let fixture = crate::archive::tests::Temp::new("cloud-native-key-path");
        let selected = fixture.0.join("key ");
        let alias = fixture.0.join("key");
        lucis_rover_ops::osfs::write(&selected, b"owned selected placeholder").unwrap();
        lucis_rover_ops::osfs::write(&alias, b"owned alias placeholder").unwrap();
        let pairs = config_pairs(
            Kind::Sftp,
            &vals(&[
                ("host", "fixture.invalid"),
                ("key_file", selected.to_str().unwrap()),
            ]),
            false,
        )
        .unwrap();
        let key = pairs
            .iter()
            .find_map(|pair| pair.strip_prefix("key_file="))
            .unwrap();
        assert_eq!(
            Path::new(key),
            lucis_rover_core::path::os_path(&selected).as_ref()
        );
        assert_eq!(std::fs::read(key).unwrap(), b"owned selected placeholder");
        assert_eq!(std::fs::read(alias).unwrap(), b"owned alias placeholder");
    }

    #[test]
    fn native_cloud_drive_classification_uses_the_prefix_not_display_text() {
        use std::{ffi::OsString, os::windows::ffi::OsStringExt};
        let mut path = OsString::from(r"Z:\owned\");
        path.push(OsString::from_wide(&[0xd800]));
        assert_eq!(letter_of(Path::new(&path)), Some('Z'));
        assert_eq!(letter_of(Path::new(r"\\?\z:\owned")), Some('Z'));
        assert_eq!(letter_of(Path::new(r"\\server\share\owned")), None);
        assert_eq!(root_label(&drive_root('Z')), "Z:");
        assert_eq!(
            root_label(Path::new(r"C:\Users\a\Cloud drives\Files")),
            r"C:\Users\a\Cloud drives\Files"
        );
        assert!(is_under(Path::new(r"z:\docs"), &drive_root('Z')));
        assert!(is_under(
            Path::new(r"C:\users\A\cloud drives\files\x"),
            Path::new(r"C:\Users\a\Cloud drives\Files")
        ));
        assert!(!is_under(
            Path::new(r"C:\Users\a\Cloud drives\Files2"),
            Path::new(r"C:\Users\a\Cloud drives\Files")
        ));
        let folder = default_folder("Work: OneDrive").unwrap();
        assert!(folder.ends_with(r"Cloud drives\Work_ OneDrive"));
    }

    #[test]
    fn unsupported_private_key_path_is_rejected_before_credentials_or_backend_work() {
        use std::cell::RefCell;

        let conn = Conn {
            id: "owned".into(),
            name: "Owned test".into(),
            kind: Kind::Sftp,
            values: vals(&[("host", "fixture.invalid")]),
            root: String::new(),
            letter: None,
            folder: None,
            automount: false,
            read_only: true,
        };
        for key in [
            "Q:ambiguous",
            "owned\0alias",
            r"C:\owned\$key",
            r"~\.ssh\key",
            r"C:\owned\%(key)s",
            "owned\nalias",
        ] {
            let mut connection = conn.clone();
            connection.values.insert("key_file".into(), key.into());
            let receipts = RefCell::new(Vec::new());
            let error = Cloud::default()
                .perform_change(
                    &Change::Save {
                        previous: None,
                        connection,
                    },
                    &BTreeMap::new(),
                    false,
                    &AtomicBool::new(false),
                    &|_| panic!("No credential/backend preparation should start"),
                    &|receipt| {
                        receipts.borrow_mut().push(receipt);
                        Ok(())
                    },
                )
                .unwrap_err();
            assert!(
                error.contains("path") || error.contains("character"),
                "{error}"
            );
            assert_eq!(*receipts.borrow(), vec![Receipt::Unchanged]);
        }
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
            folder: None,
            automount: true,
            read_only: false,
        };
        assert_eq!(c.summary(), "sftp://me@pi.local › /srv");
        assert_eq!(c.remote(), "mp1:/srv");
    }
}
