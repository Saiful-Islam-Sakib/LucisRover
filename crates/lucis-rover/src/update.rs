//! Installed-app housekeeping and self-update.
//!
//! An installed copy runs from `<root>\app\<version>\` (see `lucis-rover-launcher`). Updating
//! downloads a signed zip, unpacks it into a new version folder and points `versions.json` at
//! it; the previous versions stay on disk (as many as the user keeps) so any of them can be
//! switched back to, optionally with the settings that were in use with it.

use std::{
    cmp::Ordering,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicU32, Ordering as AtomicOrdering},
    },
    thread,
};

use ed25519_dalek::{Signature, VerifyingKey};
use lucis_rover_launcher::{APP_EXE, Layout, cmp_versions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    session::Session,
    settings::{Settings, UpdateSource},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Ed25519 public key (hex) that update packages must be signed with; written by
/// `scripts\release-key.ps1`. A build without one can check for updates but won't install them.
const PUBLIC_KEY: &str = include_str!("../update-key.pub");

fn public_key() -> String {
    // Development builds can be tested against a throwaway key.
    #[cfg(debug_assertions)]
    if let Ok(k) = std::env::var("LUCIS_ROVER_UPDATE_KEY") {
        return k;
    }
    PUBLIC_KEY.to_owned()
}

/// GitHub repository (`owner/name`) used when the user hasn't set one; set at build time.
pub const DEFAULT_REPO: &str = match option_env!("LUCIS_ROVER_UPDATE_REPO") {
    Some(r) => r,
    None => "",
};

const MANIFEST: &str = "update.json";
/// Settings saved when leaving a version, kept inside that version's folder.
const BACKUP: &str = "config-backup";
/// Asks a version to restore its settings backup on its next start.
const RESTORE: &str = ".restore-config";

/// The install layout when running from an installed copy (`<root>\app\<version>\`); `None`
/// for a development build or a portable copy.
pub fn layout() -> Option<&'static Layout> {
    static LAYOUT: OnceLock<Option<Layout>> = OnceLock::new();
    LAYOUT
        .get_or_init(|| {
            let exe = std::env::current_exe().ok()?;
            Layout::of_app_exe(&exe)
        })
        .as_ref()
}

/// The program to start for a new window: the launcher when installed, so a new window always
/// opens the current version.
pub fn launch_exe() -> io::Result<PathBuf> {
    match layout() {
        Some(l) => Ok(l.launcher()),
        None => std::env::current_exe(),
    }
}

/// Called every frame; after the second one, tells the launcher this version starts fine.
pub fn frame_drawn() {
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    if FRAMES.fetch_add(1, AtomicOrdering::Relaxed) == 2
        && let Some(l) = layout()
        && !l.is_healthy(VERSION)
    {
        let _ = l.mark_healthy(VERSION);
    }
}

/// Runs before the settings are read: after switching back to this version with "restore its
/// settings", copies that version's settings backup into place.
pub fn before_start() {
    let Some(l) = layout() else { return };
    let dir = l.version_dir(VERSION);
    if fs::remove_file(dir.join(RESTORE)).is_ok()
        && let Some(cfg) = Session::dir()
    {
        let _ = copy_json(&dir.join(BACKUP), &cfg);
    }
}

/// Background cleanup at startup: drops versions beyond `keep`, leftover downloads and
/// half-unpacked folders, and forgets failures of versions that are gone.
pub fn housekeeping(keep: usize) {
    let Some(l) = layout() else { return };
    thread::spawn(move || {
        let _ = fs::remove_dir_all(l.root.join("downloads"));
        for e in fs::read_dir(l.app_dir()).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().ends_with(".partial") {
                let _ = fs::remove_dir_all(e.path());
            }
        }
        l.prune(VERSION, keep);
        let mut st = l.load();
        let installed = l.installed();
        let before = st.bad.len();
        st.bad.retain(|v| installed.contains(v));
        if st.bad.len() != before {
            let _ = l.save(&st);
        }
    });
}

fn copy_json(from: &Path, to: &Path) -> io::Result<usize> {
    fs::create_dir_all(to)?;
    let mut n = 0;
    for e in fs::read_dir(from)?.flatten() {
        let p = e.path();
        if p.is_file()
            && p.extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("json"))
        {
            fs::copy(&p, to.join(e.file_name()))?;
            n += 1;
        }
    }
    Ok(n)
}

/// Saves the current settings into this version's folder, so switching back to it later can
/// bring them back.
fn backup_config(l: &Layout) {
    if let Some(cfg) = Session::dir() {
        let _ = copy_json(&cfg, &l.version_dir(VERSION).join(BACKUP));
    }
}

// ---- versions on disk -----------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub version: String,
    /// The version running now.
    pub running: bool,
    /// The version the launcher starts next time.
    pub selected: bool,
    pub started_ok: bool,
    pub failed: bool,
    pub has_backup: bool,
}

/// Installed versions, newest first (empty for a development or portable copy).
pub fn installed() -> Vec<Installed> {
    let Some(l) = layout() else {
        return Vec::new();
    };
    let st = l.load();
    let selected = l.choose(&st);
    l.installed()
        .into_iter()
        .map(|v| Installed {
            running: v == VERSION,
            selected: selected.as_deref() == Some(v.as_str()),
            started_ok: l.is_healthy(&v),
            failed: st.bad.contains(&v),
            has_backup: l.version_dir(&v).join(BACKUP).is_dir(),
            version: v,
        })
        .collect()
}

/// Makes `version` the one that starts next time (a rollback, or going forward again).
pub fn switch_to(version: &str, restore_settings: bool) -> Result<(), String> {
    let l = layout().ok_or("Only an installed copy can switch versions.")?;
    if !l.version_exe(version).is_file() {
        return Err(format!("Version {version} isn't installed any more."));
    }
    backup_config(l);
    let dir = l.version_dir(version);
    if restore_settings && dir.join(BACKUP).is_dir() {
        fs::write(dir.join(RESTORE), b"").map_err(|e| e.to_string())?;
    } else {
        let _ = fs::remove_file(dir.join(RESTORE));
    }
    let mut st = l.load();
    st.current = Some(version.to_owned());
    st.bad.retain(|v| v != version);
    l.save(&st)
        .map_err(|e| format!("Couldn't save the version choice: {e}"))
}

/// Starts the launcher (the current version) for a restart; `on_exit` calls it after saving.
pub fn spawn_launcher() -> io::Result<()> {
    Command::new(launch_exe()?).spawn().map(drop)
}

// ---- update source and manifest -------------------------------------------------------

/// `update.json`, published next to the package.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub version: String,
    pub notes: String,
    /// The zip: a file name next to the manifest, or a full URL.
    pub url: String,
    /// SHA-256 of the zip, hex.
    pub sha256: String,
    /// Ed25519 signature (hex) of [`lucis_rover_launcher::update_message`], by the release key.
    pub signature: String,
    /// The release key that made `signature`, certified by the root key. Without one, the
    /// root key itself must have signed the package.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_key: Option<KeyCert>,
}

/// A release key certified by the root key built into the app (two-level keys: the root key
/// stays offline and only certifies release keys; release keys sign packages).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyCert {
    /// Rotation number. Once a copy has seen key N, it refuses keys numbered below N, so a
    /// leaked old release key stops working after a rotation.
    pub serial: u32,
    /// Ed25519 public key, hex.
    pub key: String,
    /// Root signature (hex) of [`lucis_rover_launcher::release_key_message`].
    pub signature: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// `owner/name`: the latest GitHub release's `update.json` asset.
    GitHub(String),
    /// A manifest URL.
    Url(String),
    /// A folder (local or a network share) holding `update.json` and the zip.
    Folder(PathBuf),
}

impl Source {
    pub fn from_settings(s: &Settings) -> Result<Source, String> {
        match s.update_source {
            UpdateSource::GitHub => {
                let r = s.update_repo.trim();
                let r = if r.is_empty() { DEFAULT_REPO } else { r };
                let r = r
                    .trim_start_matches("https://github.com/")
                    .trim_end_matches('/');
                let ok = r.split('/').count() == 2
                    && r.split('/').all(|p| {
                        !p.is_empty()
                            && p.chars()
                                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
                    });
                if ok {
                    Ok(Source::GitHub(r.to_owned()))
                } else {
                    Err(
                        "Enter the GitHub repository updates come from (owner/name) in \
                         Settings › Updates."
                            .to_owned(),
                    )
                }
            }
            UpdateSource::Custom => {
                let c = s.update_custom.trim();
                if c.is_empty() {
                    Err("Enter the update address or folder in Settings › Updates.".to_owned())
                } else if c.starts_with("https://") || c.starts_with("http://") {
                    Ok(Source::Url(if c.ends_with(".json") {
                        c.to_owned()
                    } else {
                        format!("{}/{MANIFEST}", c.trim_end_matches('/'))
                    }))
                } else {
                    Ok(Source::Folder(PathBuf::from(c)))
                }
            }
        }
    }
}

/// Where the package named by a manifest is found.
enum Base {
    Assets(Vec<(String, String)>),
    Url(String),
    Folder(PathBuf),
}

enum Package {
    Url(String),
    File(PathBuf),
}

fn fetch_manifest(src: &Source) -> Result<(Manifest, Base), String> {
    let (text, base) = match src {
        Source::GitHub(repo) => {
            let json = curl(
                &format!("https://api.github.com/repos/{repo}/releases/latest"),
                None,
                60,
            )
            .map_err(|e| format!("Couldn't get the latest release of {repo}: {e}"))?;
            let v: serde_json::Value =
                serde_json::from_str(&json).map_err(|_| "GitHub sent an unexpected reply.")?;
            let assets: Vec<(String, String)> = v["assets"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|a| {
                    Some((
                        a["name"].as_str()?.to_owned(),
                        a["browser_download_url"].as_str()?.to_owned(),
                    ))
                })
                .collect();
            let url = assets
                .iter()
                .find(|(n, _)| n == MANIFEST)
                .map(|(_, u)| u.clone())
                .ok_or_else(|| format!("The latest release of {repo} has no {MANIFEST}."))?;
            (curl(&url, None, 60)?, Base::Assets(assets))
        }
        Source::Url(url) => (curl(url, None, 60)?, Base::Url(url.clone())),
        Source::Folder(dir) => (
            fs::read_to_string(dir.join(MANIFEST))
                .map_err(|e| format!("Couldn't read {}: {e}", dir.join(MANIFEST).display()))?,
            Base::Folder(dir.clone()),
        ),
    };
    let m: Manifest = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("The update information is invalid: {e}"))?;
    if !valid_version(&m.version) {
        return Err(format!(
            "The update has an invalid version \"{}\".",
            m.version
        ));
    }
    Ok((m, base))
}

fn valid_version(v: &str) -> bool {
    !v.is_empty()
        && v.len() <= 40
        && v.chars().next().is_some_and(|c| c.is_ascii_digit())
        && v.chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-+".contains(c))
}

fn package(m: &Manifest, base: &Base) -> Result<Package, String> {
    let u = m.url.trim();
    if u.starts_with("https://") || u.starts_with("http://") {
        return Ok(Package::Url(u.to_owned()));
    }
    let name = Path::new(u)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or("The update doesn't name its package.")?;
    Ok(match base {
        Base::Assets(a) => Package::Url(
            a.iter()
                .find(|(n, _)| n == name)
                .map(|(_, u)| u.clone())
                .ok_or_else(|| format!("The release has no {name}."))?,
        ),
        Base::Url(m) => Package::Url(format!(
            "{}/{name}",
            m.rsplit_once('/').map_or(m.as_str(), |(b, _)| b)
        )),
        Base::Folder(d) => Package::File(d.join(name)),
    })
}

/// Fetches with Windows' own curl.exe: no TLS stack to ship, and proxies work as in Windows.
fn curl(url: &str, out: Option<&Path>, secs: u64) -> Result<String, String> {
    let mut c = Command::new("curl.exe");
    c.args(["-fsSL", "--retry", "2", "--connect-timeout", "20", "-A"])
        .arg(format!("LucisRover/{VERSION}"));
    if url.starts_with("https://api.github.com/") {
        c.args(["-H", "Accept: application/vnd.github+json"]);
    }
    if let Some(o) = out {
        c.arg("-o").arg(o);
    }
    c.arg(url);
    crate::components::output(&mut c, secs)
}

// ---- verification and install ---------------------------------------------------------

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

fn parse_key(hex_key: &str) -> Option<VerifyingKey> {
    let key: [u8; 32] = unhex(hex_key)?.try_into().ok()?;
    VerifyingKey::from_bytes(&key).ok()
}

fn parse_sig(hex_sig: &str) -> Option<Signature> {
    let sig: [u8; 64] = unhex(hex_sig)?.try_into().ok()?;
    Some(Signature::from_bytes(&sig))
}

/// The key that must have signed `m`'s package, and its rotation number: the release key when
/// the root key certified it and it isn't older than `min_serial`, else the root key itself (0).
pub fn signing_key(
    m: &Manifest,
    root_key: &str,
    min_serial: u32,
) -> Result<(VerifyingKey, u32), String> {
    let root = parse_key(root_key).ok_or(
        "This build has no update key, so it can't verify updates. Install the new version with its installer.",
    )?;
    let Some(cert) = &m.release_key else {
        return Ok((root, 0));
    };
    let key = parse_key(&cert.key)
        .zip(parse_sig(&cert.signature))
        .filter(|(_, sig)| {
            root.verify_strict(
                lucis_rover_launcher::release_key_message(cert.serial, &cert.key).as_bytes(),
                sig,
            )
            .is_ok()
        })
        .map(|(key, _)| key)
        .ok_or(
            "The update's signing key isn't certified by the app's author. It was not installed.",
        )?;
    if cert.serial < min_serial {
        return Err(format!(
            "The update is signed with a retired key (#{}; this copy already trusts #{min_serial}). \
             It was not installed.",
            cert.serial
        ));
    }
    Ok((key, cert.serial))
}

/// Checks the package's checksum and its signature (see [`signing_key`]); returns the
/// signing key's rotation number.
pub fn verify(
    m: &Manifest,
    package: &[u8],
    root_key: &str,
    min_serial: u32,
) -> Result<u32, String> {
    let sha = hex(&Sha256::digest(package));
    if !sha.eq_ignore_ascii_case(m.sha256.trim()) {
        return Err("The download is damaged (its checksum doesn't match).".to_owned());
    }
    let (key, serial) = signing_key(m, root_key, min_serial)?;
    let sig = parse_sig(&m.signature).ok_or("The update isn't signed.")?;
    key.verify_strict(
        lucis_rover_launcher::update_message(&m.version, &sha).as_bytes(),
        &sig,
    )
    .map(|()| serial)
    .map_err(|_| {
        "The update's signature doesn't match, so it wasn't published by the app's author. \
         It was not installed."
            .to_owned()
    })
}

/// Remembers which release key numbers this install still accepts; shared by every version
/// in the install, so rolling back doesn't bring a retired key back.
const TRUST: &str = "trust.json";

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Trust {
    min_key_serial: u32,
}

fn min_serial(l: &Layout) -> u32 {
    fs::read_to_string(l.root.join(TRUST))
        .ok()
        .and_then(|s| serde_json::from_str::<Trust>(&s).ok())
        .map_or(0, |t| t.min_key_serial)
}

/// Retires release keys numbered below `serial` (called only with root-certified numbers).
fn raise_min_serial(l: &Layout, serial: u32) {
    if serial > min_serial(l) {
        let t = Trust {
            min_key_serial: serial,
        };
        if let Ok(s) = serde_json::to_string(&t) {
            let _ = fs::write(l.root.join(TRUST), s);
        }
    }
}

fn install(l: &Layout, m: &Manifest, base: &Base, progress: &dyn Fn(String)) -> Result<(), String> {
    let v = &m.version;
    let st = l.load();
    if st.current.as_deref() == Some(v.as_str()) && l.version_exe(v).is_file() {
        return Ok(());
    }
    // Refuse a retired or uncertified key before downloading anything.
    signing_key(m, &public_key(), min_serial(l))?;
    let downloads = l.root.join("downloads");
    fs::create_dir_all(&downloads).map_err(|e| e.to_string())?;
    let zip = downloads.join(format!("lucis-rover-{v}.zip"));
    progress(format!("Downloading Lucis Rover {v}…"));
    match package(m, base)? {
        Package::Url(u) => {
            curl(&u, Some(&zip), 1800).map_err(|e| format!("Download failed: {e}"))?;
        }
        Package::File(p) => {
            fs::copy(&p, &zip).map_err(|e| format!("Couldn't copy {}: {e}", p.display()))?;
        }
    }
    let bytes = fs::read(&zip).map_err(|e| e.to_string())?;
    let _ = fs::remove_file(&zip);
    progress("Verifying the signature…".to_owned());
    let serial = verify(m, &bytes, &public_key(), min_serial(l))?;
    raise_min_serial(l, serial);
    progress(format!("Installing Lucis Rover {v}…"));
    let tmp = l.app_dir().join(format!("{v}.partial"));
    let _ = fs::remove_dir_all(&tmp);
    zip::ZipArchive::new(io::Cursor::new(bytes))
        .and_then(|mut z| z.extract(&tmp))
        .map_err(|e| format!("Couldn't unpack the update: {e}"))?;
    if !tmp.join(APP_EXE).is_file() {
        let _ = fs::remove_dir_all(&tmp);
        return Err(format!("The update package has no {APP_EXE}."));
    }
    let dest = l.version_dir(v);
    if dest.exists() {
        fs::remove_dir_all(&dest)
            .map_err(|e| format!("Couldn't replace {}: {e}", dest.display()))?;
    }
    fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    backup_config(l);
    let mut st = l.load();
    st.current = Some(v.clone());
    st.bad.retain(|b| b != v);
    l.save(&st)
        .map_err(|e| format!("Couldn't save the version choice: {e}"))
}

// ---- background updater ---------------------------------------------------------------

#[derive(Default)]
pub struct State {
    /// What's running now, e.g. "Downloading…".
    pub busy: Option<String>,
    pub message: Option<Result<String, String>>,
    /// A newer version found by the last check.
    pub available: Option<Manifest>,
    pub checked: bool,
    /// Installed and waiting for a restart.
    pub ready: Option<String>,
    /// Shown once as a notification.
    pub notice: Option<String>,
}

#[derive(Clone)]
pub struct Updater {
    pub state: Arc<Mutex<State>>,
    repaint: Arc<dyn Fn() + Send + Sync>,
}

impl Updater {
    pub fn new(repaint: impl Fn() + Send + Sync + 'static) -> Self {
        Self {
            state: Default::default(),
            repaint: Arc::new(repaint),
        }
    }

    pub fn take_notice(&self) -> Option<String> {
        self.state.lock().unwrap().notice.take()
    }

    /// Looks for a newer version; with `install`, also installs it (used next start, or after
    /// "Restart now"). `background` is the startup check: it reports through a notification
    /// and stays quiet about errors.
    pub fn check(&self, source: Result<Source, String>, install: bool, background: bool) {
        {
            let mut s = self.state.lock().unwrap();
            if s.busy.is_some() {
                return;
            }
            s.busy = Some("Checking for updates…".to_owned());
            s.message = None;
        }
        (self.repaint)();
        let me = self.clone();
        thread::spawn(move || {
            let r = me.run(source, install, background);
            let mut s = me.state.lock().unwrap();
            s.busy = None;
            s.checked = true;
            if !(background && r.is_err()) {
                s.message = Some(r);
            }
            drop(s);
            (me.repaint)();
        });
    }

    fn run(
        &self,
        source: Result<Source, String>,
        then_install: bool,
        background: bool,
    ) -> Result<String, String> {
        let (m, base) = fetch_manifest(&source?)?;
        // A newer root-certified release key retires older ones even before it's used for an
        // install, so a leaked old key can't be used against this copy afterwards.
        if let Some(l) = layout()
            && let Ok((_, serial)) = signing_key(&m, &public_key(), min_serial(l))
        {
            raise_min_serial(l, serial);
        }
        if cmp_versions(&m.version, VERSION) != Ordering::Greater {
            self.state.lock().unwrap().available = None;
            return Ok(format!("Lucis Rover {VERSION} is the latest version."));
        }
        let v = m.version.clone();
        self.state.lock().unwrap().available = Some(m.clone());
        let Some(l) = layout().filter(|_| then_install) else {
            if background {
                self.state.lock().unwrap().notice = Some(format!(
                    "Lucis Rover {v} is available. Install it from Settings › Updates."
                ));
            }
            return Ok(format!("Lucis Rover {v} is available."));
        };
        let progress = |text: String| {
            self.state.lock().unwrap().busy = Some(text);
            (self.repaint)();
        };
        install(l, &m, &base, &progress)?;
        let mut s = self.state.lock().unwrap();
        s.ready = Some(v.clone());
        if background {
            s.notice = Some(format!(
                "Lucis Rover {v} was installed and opens the next time you start the app."
            ));
        }
        Ok(format!(
            "Lucis Rover {v} is installed. Restart to start using it."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    #[test]
    fn signature_check() {
        let key = SigningKey::from_bytes(&[7; 32]);
        let public = hex(key.verifying_key().as_bytes());
        let zip = b"package bytes";
        let sha = hex(&Sha256::digest(zip));
        let mut m = Manifest {
            version: "1.2.0".into(),
            sha256: sha.clone(),
            signature: hex(&key
                .sign(lucis_rover_launcher::update_message("1.2.0", &sha).as_bytes())
                .to_bytes()),
            ..Default::default()
        };
        assert_eq!(verify(&m, zip, &public, 0), Ok(0));
        assert!(verify(&m, b"tampered", &public, 0).is_err());
        assert!(verify(&m, zip, "", 0).is_err());
        // A signature for another version can't be reused.
        m.version = "9.9.9".into();
        assert!(verify(&m, zip, &public, 0).is_err());
    }

    fn cert(root: &SigningKey, serial: u32, key: &SigningKey) -> KeyCert {
        let key = hex(key.verifying_key().as_bytes());
        KeyCert {
            serial,
            signature: hex(&root
                .sign(lucis_rover_launcher::release_key_message(serial, &key).as_bytes())
                .to_bytes()),
            key,
        }
    }

    #[test]
    fn release_key_rotation() {
        let root = SigningKey::from_bytes(&[1; 32]);
        let root_pub = hex(root.verifying_key().as_bytes());
        let (rel1, rel2) = (
            SigningKey::from_bytes(&[2; 32]),
            SigningKey::from_bytes(&[3; 32]),
        );
        let zip = b"package bytes";
        let sha = hex(&Sha256::digest(zip));
        let signed = |by: &SigningKey, release_key: Option<KeyCert>| Manifest {
            version: "1.2.0".into(),
            sha256: sha.clone(),
            signature: hex(&by
                .sign(lucis_rover_launcher::update_message("1.2.0", &sha).as_bytes())
                .to_bytes()),
            release_key,
            ..Default::default()
        };
        // A certified release key works; the root key can still sign directly.
        assert_eq!(
            verify(
                &signed(&rel1, Some(cert(&root, 1, &rel1))),
                zip,
                &root_pub,
                0
            ),
            Ok(1)
        );
        assert_eq!(
            verify(
                &signed(&rel2, Some(cert(&root, 2, &rel2))),
                zip,
                &root_pub,
                1
            ),
            Ok(2)
        );
        assert_eq!(verify(&signed(&root, None), zip, &root_pub, 2), Ok(0));
        // After key 2 was seen, a leaked key 1 is refused even with its valid certificate.
        assert!(
            verify(
                &signed(&rel1, Some(cert(&root, 1, &rel1))),
                zip,
                &root_pub,
                2
            )
            .is_err()
        );
        // A release key can't certify itself or a successor; only the root key can.
        assert!(
            verify(
                &signed(&rel2, Some(cert(&rel1, 2, &rel2))),
                zip,
                &root_pub,
                0
            )
            .is_err()
        );
        // Signed by a key other than the certified one.
        assert!(
            verify(
                &signed(&rel2, Some(cert(&root, 1, &rel1))),
                zip,
                &root_pub,
                0
            )
            .is_err()
        );
        // Without a certificate, a release key is just an unknown key.
        assert!(verify(&signed(&rel1, None), zip, &root_pub, 0).is_err());
        // The rotation number is part of what the root signed.
        let mut c = cert(&root, 1, &rel1);
        c.serial = 5;
        assert!(verify(&signed(&rel1, Some(c)), zip, &root_pub, 0).is_err());
    }

    #[test]
    fn sources() {
        let mut s = Settings {
            update_repo: "https://github.com/me/proj/".into(),
            ..Settings::default()
        };
        assert_eq!(
            Source::from_settings(&s),
            Ok(Source::GitHub("me/proj".into()))
        );
        s.update_source = UpdateSource::Custom;
        s.update_custom = "https://example.com/mp".into();
        assert_eq!(
            Source::from_settings(&s),
            Ok(Source::Url("https://example.com/mp/update.json".into()))
        );
        s.update_custom = r"\\server\share\mp".into();
        assert_eq!(
            Source::from_settings(&s),
            Ok(Source::Folder(PathBuf::from(r"\\server\share\mp")))
        );
        assert!(valid_version("0.2.0-beta.1"));
        assert!(!valid_version(r"..\..\evil"));
    }
}
