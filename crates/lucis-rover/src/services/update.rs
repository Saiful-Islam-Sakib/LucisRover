//! Installed-app housekeeping and self-update.
//!
//! An installed copy runs from `<root>\app\<version>\` (see `lucis-rover-launcher`). Updating
//! downloads a signed zip, unpacks it into a new version folder and points `versions.json` at
//! it; the previous versions stay on disk (as many as the user keeps) so any of them can be
//! switched back to, optionally with the settings that were in use with it.

use std::{
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        OnceLock,
        atomic::{AtomicU32, Ordering as AtomicOrdering},
    },
    time::Duration,
};

use ed25519_dalek::{Signature, VerifyingKey};
use lucis_rover_launcher::{APP_EXE, Layout, cmp_versions, valid_version};
use lucis_rover_platform::fs::os_path;
use lucis_rover_services::persistence::{lock_directory_writes, snapshots};
use lucis_rover_services::updates::{MAX_PACKAGE_BYTES, publish_package};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    session::Session,
    settings::{Settings, UpdateSource},
};

pub(crate) mod delivery;
mod owner;
mod trust;
use delivery::{MANIFEST_LIMIT, download, read_local};
pub use owner::{Request, Updater};
use trust::TrustStore;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Ed25519 public key (hex) that update packages must be signed with; written by
/// `scripts\release-key.ps1`. A build without one can check for updates but won't install them.
const PUBLIC_KEY: &str = include_str!(r"..\..\update-key.pub");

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
static RESTORE_ERROR: OnceLock<Option<String>> = OnceLock::new();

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

/// After the app restarts itself with another renderer, the first process stays until the
/// restarted one has drawn (or exited, or 45 s passed, the launcher's own watch): the launcher
/// takes an early exit before that as a version that can't start, and goes back a version.
pub fn wait_for_restarted(child: &mut std::process::Child) {
    wait_until_started(child, Duration::from_secs(45), || {
        layout().is_none_or(|l| l.is_healthy(VERSION).unwrap_or(false))
    });
}

fn wait_until_started(
    child: &mut std::process::Child,
    limit: Duration,
    started: impl Fn() -> bool,
) {
    let begun = std::time::Instant::now();
    while begun.elapsed() < limit && !started() && matches!(child.try_wait(), Ok(None)) {
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// Called every frame; after the second one, tells the launcher this version starts fine and
/// points the installer's Apps & features entry at it. Returns a notice when only that entry
/// couldn't be updated.
pub fn frame_drawn() -> Result<Option<String>, String> {
    static FRAMES: AtomicU32 = AtomicU32::new(0);
    if FRAMES.fetch_add(1, AtomicOrdering::Relaxed) == 2
        && let Some(l) = layout()
    {
        l.mark_healthy(VERSION).map_err(|error| {
            format!("Startup health acknowledgment failed: {error}. Existing files were kept; the launcher may not recognize this version as having started.")
        })?;
        if let Err(error) = l.sync_uninstall_entry(VERSION) {
            return Ok(Some(format!(
                "Couldn't update the version shown in Windows' Apps & features: {error}"
            )));
        }
    }
    Ok(None)
}

pub fn retain_running_version() -> io::Result<()> {
    lucis_rover_launcher::retain_running_version()
}

/// Runs before configuration is read. Interrupted restoration requires an explicit UI decision.
pub fn before_start() {
    RESTORE_ERROR.get_or_init(|| {
        let l = layout()?;
        let dir = l.version_dir(VERSION);
        snapshots::restore_requested(
            &dir.join(BACKUP),
            &dir.join(RESTORE),
            Session::dir().as_deref(),
        )
        .err()
        .map(|error| {
            format!(
                "Configuration restore paused: {error} Open Settings > Updates to retry the retained snapshot or keep current settings."
            )
        })
    });
}

fn restore_error() -> Option<&'static String> {
    RESTORE_ERROR.get().and_then(Option::as_ref)
}

/// Cleans only producer-receipted outputs; unknown downloads and partial folders are retained.
fn housekeeping(keep: usize) -> Result<Vec<String>, String> {
    let Some(l) = layout() else {
        return Ok(Vec::new());
    };
    let _writes = lock_directory_writes(&l.root).map_err(|error| error.to_string())?;
    let mut st = l.load().map_err(|error| error.to_string())?;
    let cleaned = l
        .prune(VERSION, keep)
        .map_err(|error| format!("Couldn't inspect old app versions: {error}"))?;
    let installed = l.installed().map_err(|error| error.to_string())?;
    if st
        .forget_missing_failures(&installed)
        .map_err(|error| error.to_string())?
    {
        st.save()
            .map_err(|error| format!("Couldn't save update housekeeping: {error}"))?;
    }
    Ok(cleaned.notes)
}

/// Saves the current settings into this version's folder, so switching back to it later can
/// bring them back.
fn backup_config(l: &Layout) -> Result<(), String> {
    let cfg = Session::dir()
        .ok_or("The configuration folder is unavailable; version selection was stopped.")?;
    let destination = l.version_dir(VERSION).join(BACKUP);
    snapshots::backup(&cfg, &destination).map_err(|error| {
        format!("Couldn't preserve the current version's configuration at {}: {error}. Its version choice was not changed.", destination.display())
    })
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
pub fn installed() -> Result<Vec<Installed>, String> {
    let Some(l) = layout() else {
        return Ok(Vec::new());
    };
    let st = l.load().map_err(|error| error.to_string())?;
    let selected = l.choose(st.state()).map_err(|error| error.to_string())?;
    l.installed()
        .map_err(|error| format!("Couldn't inspect installed app versions: {error}"))?
        .into_iter()
        .map(|v| {
            Ok(Installed {
                running: v == VERSION,
                selected: selected.as_deref() == Some(v.as_str()),
                started_ok: l.is_healthy(&v)?,
                failed: st.state().bad.contains(&v),
                has_backup: snapshots::has_backup(&l.version_dir(&v).join(BACKUP))?,
                version: v,
            })
        })
        .collect::<io::Result<Vec<_>>>()
        .map_err(|error| {
            format!("Couldn't inspect installed-version health or configuration backups: {error}")
        })
}

/// Makes `version` the one that starts next time (a rollback, or going forward again).
pub fn switch_to(version: &str, restore_settings: bool) -> Result<(), String> {
    let l = layout().ok_or("Only an installed copy can switch versions.")?;
    let _writes = lock_directory_writes(&l.root).map_err(|error| error.to_string())?;
    let mut st = l.load().map_err(|error| error.to_string())?;
    if !valid_version(version) {
        return Err("The requested app version name is invalid.".to_owned());
    }
    if !l.version_exe(version).is_file() {
        return Err(format!("Version {version} isn't installed any more."));
    }
    let _usage = lucis_rover_services::updates::for_launch(&l.root, version)
        .map_err(|error| error.to_string())?;
    backup_config(l)?;
    let dir = l.version_dir(version);
    snapshots::request_restore(&dir.join(BACKUP), &dir.join(RESTORE), restore_settings)
        .map_err(|error| format!("Couldn't prepare the configuration choice: {error}"))?;
    st.select(version).map_err(|error| error.to_string())?;
    st.save()
        .map_err(|e| format!("Couldn't save the version choice: {e}"))
}

fn resolve_restore(retry: bool) -> Result<bool, String> {
    let l = layout().ok_or("Only an installed copy has version configuration restoration.")?;
    let dir = l.version_dir(VERSION);
    if !retry {
        snapshots::cancel_restore(&dir.join(RESTORE)).map_err(|error| error.to_string())?;
        return Ok(false);
    }
    let _writes = lock_directory_writes(&l.root).map_err(|error| error.to_string())?;
    let mut state = l.load().map_err(|error| error.to_string())?;
    state.select(VERSION).map_err(|error| error.to_string())?;
    snapshots::retry_restore(&dir.join(BACKUP), &dir.join(RESTORE))
        .map_err(|error| error.to_string())?;
    state.save().map_err(|error| {
        format!(
            "The retained restore request was re-armed, but its version selection could not be confirmed: {error}. It was not replayed in this window."
        )
    })?;
    Ok(true)
}

/// Starts the launcher (the current version) for a restart; `on_exit` calls it after saving.
pub fn spawn_launcher() -> io::Result<()> {
    // This window is still running while it saves, so the restart mustn't hand over to it.
    Command::new(launch_exe()?)
        .arg(crate::services::instance::NEW_WINDOW)
        .spawn()
        .map(drop)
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
#[derive(Debug)]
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
            let json = download(
                &format!("https://api.github.com/repos/{repo}/releases/latest"),
                60,
                MANIFEST_LIMIT,
            )
            .and_then(manifest_text)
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
            (
                manifest_text(download(&url, 60, MANIFEST_LIMIT)?)?,
                Base::Assets(assets),
            )
        }
        Source::Url(url) => (
            manifest_text(download(url, 60, MANIFEST_LIMIT)?)?,
            Base::Url(url.clone()),
        ),
        Source::Folder(dir) => (
            manifest_text(read_local(&dir.join(MANIFEST), MANIFEST_LIMIT)?)?,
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

fn manifest_text(bytes: Vec<u8>) -> Result<String, String> {
    String::from_utf8(bytes)
        .map_err(|error| format!("The update information is not valid UTF-8: {error}"))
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

fn install(
    l: &Layout,
    m: &Manifest,
    base: &Base,
    progress: &dyn Fn(String) -> Result<(), String>,
) -> Result<(), String> {
    install_using(l, m, base, &public_key(), progress, backup_config)
}

fn install_using(
    l: &Layout,
    m: &Manifest,
    base: &Base,
    root_key: &str,
    progress: &dyn Fn(String) -> Result<(), String>,
    backup: impl FnOnce(&Layout) -> Result<(), String>,
) -> Result<(), String> {
    if !valid_version(&m.version) {
        return Err("The requested update version is invalid; no files were changed.".into());
    }
    let mut trust = TrustStore::open(l)?;
    let v = &m.version;
    let mut st = l.load().map_err(|error| error.to_string())?;
    match fs::symlink_metadata(os_path(&l.version_dir(v))) {
        Ok(_) => {
            return Err(format!(
                "Version {v} already has an installation entry. Its contents were kept; use Restart and switch for an installed version."
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(format!(
                "Couldn't inspect the version destination: {error}. Installation was stopped."
            ));
        }
    }
    // Refuse a retired or uncertified key before downloading anything.
    signing_key(m, root_key, trust.minimum())?;
    progress(format!("Downloading Lucis Rover {v}…"))?;
    let bytes = match package(m, base)? {
        Package::Url(url) => download(&url, 1800, MAX_PACKAGE_BYTES)?,
        Package::File(path) => read_local(&path, MAX_PACKAGE_BYTES)?,
    };
    progress("Verifying the signature…".to_owned())?;
    let serial = verify(m, &bytes, root_key, trust.minimum())?;
    trust.raise(serial)?;
    progress(format!("Installing Lucis Rover {v}…"))?;
    publish_package(&l.root, v, &bytes, APP_EXE)
        .map_err(|error| format!("Couldn't publish the update: {error}"))?;
    drop(bytes);
    backup(l).map_err(|error| format!(
        "Version {v} was published but not selected: {error}. Its files were retained; resolve the backup error and use Restart and switch."
    ))?;
    st.select(v).and_then(|()| st.save()).map_err(|error| format!(
        "Version {v} was published, but its selection could not be confirmed: {error}. Its files were retained; inspect installed versions before retrying the choice."
    ))
}

#[cfg(test)]
mod publication_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn sleeper() -> std::process::Child {
        std::process::Command::new(
            lucis_rover_platform::system_info::system_tool(
                lucis_rover_platform::system_info::SystemTool::PowerShell,
            )
            .unwrap(),
        )
        .args(["-NoProfile", "-Command", "Start-Sleep -Seconds 20"])
        .spawn()
        .unwrap()
    }

    #[test]
    fn restart_wait_ends_when_the_new_copy_has_started() {
        let mut child = sleeper();
        let begun = std::time::Instant::now();
        wait_until_started(&mut child, Duration::from_secs(10), || true);
        assert!(begun.elapsed() < Duration::from_secs(2));
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn restart_wait_ends_when_the_new_copy_exits_or_time_is_up() {
        let mut child = sleeper();
        let _ = child.kill();
        let _ = child.wait();
        let begun = std::time::Instant::now();
        wait_until_started(&mut child, Duration::from_secs(10), || false);
        assert!(
            begun.elapsed() < Duration::from_secs(2),
            "an exited copy ends the wait"
        );

        let mut child = sleeper();
        let begun = std::time::Instant::now();
        wait_until_started(&mut child, Duration::from_millis(600), || false);
        assert!(
            begun.elapsed() >= Duration::from_millis(600),
            "a running copy is waited for"
        );
        let _ = child.kill();
        let _ = child.wait();
    }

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
