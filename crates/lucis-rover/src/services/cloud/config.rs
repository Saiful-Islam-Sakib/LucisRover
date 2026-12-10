use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use lucis_rover_ops::osfs;
use lucis_rover_platform::credentials::{self, StoreLock};

const ENCRYPTED_HEADER: &[u8] = b"# Encrypted rclone configuration File";

pub(super) fn backend_path(path: &Path) -> Result<PathBuf, String> {
    external_path(path, "the cloud configuration path")
        .map_err(|error| format!("{error} No key was changed."))
}

pub(super) fn external_path(path: &Path, role: &str) -> Result<PathBuf, String> {
    let text = path.to_str().ok_or_else(|| {
        format!("rclone cannot safely use {role} containing invalid UTF-16. Choose a different path; no backend request was started.")
    })?;
    if text.contains('\0') {
        return Err(format!("{role} contains a null character."));
    }
    if !path.is_absolute()
        && matches!(
            path.components().next(),
            Some(std::path::Component::Prefix(_))
        )
    {
        return Err(format!(
            "Use an absolute path for {role}; drive-relative paths are ambiguous."
        ));
    }
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .map_err(|error| format!("Couldn't resolve {role}: {error}"))?
            .join(path)
    };
    if !path.is_absolute() {
        return Err(format!(
            "Use an absolute path for {role}; drive-relative paths are ambiguous."
        ));
    }
    if path.to_str().is_none() {
        return Err(format!(
            "The resolved {role} contains invalid UTF-16. Choose a different path; no backend request was started."
        ));
    }
    Ok(osfs::os_path(&path).into_owned())
}

pub(super) struct Prepared {
    pub key: String,
    pub encrypted: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Format {
    Missing,
    Empty,
    Plain,
    Encrypted,
}

struct Snapshot {
    format: Format,
    _file: Option<File>,
}

fn inspect(path: &Path) -> io::Result<Snapshot> {
    let mut file = match osfs::open_snapshot(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Snapshot {
                format: Format::Missing,
                _file: None,
            });
        }
        Err(error) => return Err(error),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "The cloud configuration is not a regular file.",
        ));
    }
    let mut header = [0; ENCRYPTED_HEADER.len()];
    let count = metadata.len().min(header.len() as u64) as usize;
    file.read_exact(&mut header[..count])?;
    let format = if count == 0 {
        Format::Empty
    } else if count == header.len() && header == ENCRYPTED_HEADER {
        Format::Encrypted
    } else {
        Format::Plain
    };
    Ok(Snapshot {
        format,
        _file: Some(file),
    })
}

pub(super) fn confirm_encrypted(path: &Path) -> Result<(), String> {
    let snapshot = inspect(path).map_err(|error| {
        format!("Couldn't verify cloud configuration encryption: {error}. Encryption completion is unconfirmed.")
    })?;
    if snapshot.format != Format::Encrypted {
        return Err("rclone finished, but the configuration is not encrypted. The file and key were kept; configuration completion is unconfirmed.".into());
    }
    Ok(())
}

trait KeyStore {
    fn read(&mut self) -> io::Result<Option<Vec<u8>>>;
    fn random(&mut self) -> io::Result<[u8; 32]>;
    fn write(&mut self, key: &[u8]) -> io::Result<()>;
}

struct WindowsStore<'a>(&'a OsStr);

impl KeyStore for WindowsStore<'_> {
    fn read(&mut self) -> io::Result<Option<Vec<u8>>> {
        credentials::read(self.0)
    }

    fn random(&mut self) -> io::Result<[u8; 32]> {
        lucis_rover_platform::random::bytes()
    }

    fn write(&mut self, key: &[u8]) -> io::Result<()> {
        credentials::write(self.0, key)
    }
}

pub(super) fn prepare(path: &Path, target: &OsStr) -> Result<(Prepared, StoreLock), String> {
    // Keep the lock through Rc's encryption command, not just credential creation.
    let lock = StoreLock::acquire(Duration::from_secs(30))
        .map_err(|error| format!("Couldn't protect cloud key initialization: {error}"))?;
    let prepared = prepare_with(path, &mut WindowsStore(target))?;
    Ok((prepared, lock))
}

pub(super) fn existing_key(path: &Path, target: &OsStr) -> Result<(String, StoreLock), String> {
    let lock = StoreLock::acquire(Duration::from_secs(30))
        .map_err(|error| format!("Couldn't protect cloud configuration inspection: {error}"))?;
    Ok((existing_key_with(path, &mut WindowsStore(target))?, lock))
}

fn existing_key_with(path: &Path, store: &mut impl KeyStore) -> Result<String, String> {
    let snapshot = inspect(path).map_err(|error| {
        format!("Couldn't inspect the existing cloud configuration: {error}. Nothing was initialized or replaced.")
    })?;
    if snapshot.format != Format::Encrypted {
        return Err("Read-only verification requires an existing encrypted cloud configuration. No file or key was created, encrypted or replaced.".into());
    }
    let key = store.read().map_err(|error| {
        format!("Couldn't read the existing cloud encryption key: {error}. Nothing was replaced.")
    })?.ok_or("The matching cloud encryption key is missing. Restore it before checking; no replacement was generated.")?;
    validate_key(key)
}

fn validate_key(key: Vec<u8>) -> Result<String, String> {
    let key = String::from_utf8(key).map_err(|_| {
        "The stored cloud encryption key is not valid UTF-8. Nothing was replaced.".to_owned()
    })?;
    if key.len() != 64 || !key.as_bytes().iter().all(u8::is_ascii_hexdigit) {
        return Err("The stored cloud encryption key is invalid. The existing configuration and credential were not replaced.".into());
    }
    Ok(key)
}

fn prepare_with(path: &Path, store: &mut impl KeyStore) -> Result<Prepared, String> {
    let snapshot = inspect(path).map_err(|error| {
        format!("Couldn't inspect the cloud configuration: {error}. No key was replaced.")
    })?;
    let stored = store.read().map_err(|error| {
        format!("Couldn't read the cloud encryption key: {error}. The existing configuration and credential were not replaced.")
    })?;
    let key = if let Some(key) = stored {
        // All application-generated keys are 32 bytes encoded as hexadecimal. Besides
        // detecting corrupt credentials, this keeps the legacy password command literal.
        validate_key(key)?
    } else {
        if matches!(snapshot.format, Format::Plain | Format::Encrypted) {
            return Err("The cloud configuration exists, but its encryption key is missing. Restore the matching key or recover the configuration before reconnecting. The existing file was not renamed or replaced.".into());
        }
        let random = store.random()
            .map_err(|error| format!("Couldn't securely generate a cloud encryption key: {error}. No key or configuration was replaced."))?;
        let key = super::hex(&random);
        store.write(key.as_bytes()).map_err(|error| {
            format!("Couldn't save the new cloud encryption key: {error}. The write may have taken effect; the next attempt will re-read it. No configuration file was renamed or replaced.")
        })?;
        key
    };
    if snapshot.format == Format::Missing {
        // Never truncate a configuration that appeared after inspection.
        let _created = osfs::create_new_guarded(path)
            .map_err(|error| format!("Couldn't create a new cloud configuration: {error}. An existing file was not overwritten; the stored key is retained."))?;
    }
    Ok(Prepared {
        key,
        encrypted: snapshot.format == Format::Encrypted,
    })
}

pub(super) fn credential_target() -> OsString {
    target_for(std::env::var_os("LUCIS_ROVER_CONFIG_DIR").as_deref())
}

fn target_for(override_dir: Option<&OsStr>) -> OsString {
    let mut target = OsString::from(super::CRED_TARGET);
    if let Some(dir) = override_dir {
        target.push("/");
        target.push(dir);
    }
    target
}

#[cfg(test)]
mod tests;
