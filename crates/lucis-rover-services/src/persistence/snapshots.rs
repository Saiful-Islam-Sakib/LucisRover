//! Exact-byte configuration backups and explicitly acknowledged startup restoration.

use super::{JsonStore, decode, lock_directory_writes, read_file, store::archive_name};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use lucis_rover_platform::fs::{FileReference, os_path};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs, io,
    path::{Component, Path, PathBuf},
};

const SNAPSHOT: &str = "configuration-snapshot.json";
const VERSION: u32 = 1;
const MAX_FILE: u64 = 65 * 1024 * 1024;
const MAX_TOTAL: u64 = 256 * 1024 * 1024;
const MAX_DOCUMENT: u64 = 352 * 1024 * 1024;
const MAX_FILES: usize = 128;
const MAX_SCAN: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    version: u32,
    files: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(with = "lucis_rover_core::path_serde")]
    name: PathBuf,
    content: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    Requested,
    Started,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Restore {
    version: u32,
    snapshot: Snapshot,
    phase: Phase,
    completed: usize,
}

impl Restore {
    fn new(snapshot: Snapshot) -> Self {
        Self {
            version: VERSION,
            snapshot,
            phase: Phase::Requested,
            completed: 0,
        }
    }

    fn validate(&self) -> io::Result<()> {
        if self.version != VERSION
            || self.completed > self.snapshot.files.len()
            || (self.phase == Phase::Requested && self.completed != 0)
        {
            return Err(invalid(
                "The restore request has an unsupported version or state.",
            ));
        }
        self.snapshot.decoded().map(drop)
    }
}

impl Snapshot {
    fn decoded(&self) -> io::Result<Vec<(PathBuf, Vec<u8>)>> {
        if self.version != VERSION || self.files.len() > MAX_FILES {
            return Err(invalid(
                "The configuration snapshot has an unsupported version or too many files.",
            ));
        }
        let mut names = HashSet::new();
        let mut total = 0u64;
        let mut files = Vec::with_capacity(self.files.len());
        for entry in &self.files {
            let mut components = entry.name.components();
            if !matches!(components.next(), Some(Component::Normal(_)))
                || components.next().is_some()
                || !is_json(&entry.name)
                || entry
                    .name
                    .as_os_str()
                    .as_encoded_bytes()
                    .iter()
                    .any(|byte| matches!(*byte, 0 | b':'))
                || !names.insert(entry.name.clone())
            {
                return Err(invalid(
                    "The snapshot contains an invalid or repeated native filename.",
                ));
            }
            if entry.content.len() as u64 > MAX_FILE.div_ceil(3) * 4 {
                return Err(invalid(
                    "A configuration snapshot entry exceeds its byte limit.",
                ));
            }
            let bytes = STANDARD.decode(&entry.content).map_err(|_| {
                invalid("A configuration snapshot entry has invalid byte encoding.")
            })?;
            total = total
                .checked_add(bytes.len() as u64)
                .ok_or_else(|| invalid("The configuration snapshot size overflowed."))?;
            if bytes.len() as u64 > MAX_FILE || total > MAX_TOTAL {
                return Err(invalid(
                    "The configuration snapshot exceeds its byte limit.",
                ));
            }
            files.push((entry.name.clone(), bytes));
        }
        // A primary's old recovery marker is archived by resolution before its selected
        // recovery marker is restored. Never prebind that marker to its old object.
        files.sort_by(|(left, _), (right, _)| {
            is_recovery(left)
                .cmp(&is_recovery(right))
                .then_with(|| left.cmp(right))
        });
        Ok(files)
    }
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn is_json(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("json"))
}

fn is_recovery(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.as_encoded_bytes().last_chunk::<14>())
        .is_some_and(|suffix| suffix.eq_ignore_ascii_case(b".recovery.json"))
}

fn is_archive(path: &Path) -> bool {
    let Some(name) = path.file_name() else {
        return false;
    };
    let Some(stem) = name.as_encoded_bytes().strip_suffix(b".json") else {
        return false;
    };
    let Some(at) = stem.len().checked_sub(32) else {
        return false;
    };
    if !stem[at..].iter().all(|byte| byte.is_ascii_hexdigit()) {
        return false;
    }
    [
        "saved-recovery",
        "live-recovery",
        "resolved",
        "completed",
        "cancelled",
    ]
    .into_iter()
    .any(|kind| stem[..at].ends_with(format!(".{kind}-").as_bytes()))
}

fn read_entry(path: &Path, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let reference = match FileReference::open_snapshot(path) {
        Ok(reference) => reference,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if reference.metadata()?.file_type().is_symlink() {
        return Err(invalid(
            "A configuration snapshot input is a link; its target was not read.",
        ));
    }
    read_file(reference.read_snapshot()?, limit).map(Some)
}

fn collect(root: &Path) -> io::Result<Snapshot> {
    let reference = FileReference::open(root)?;
    if !reference.metadata()?.is_dir() || reference.metadata()?.file_type().is_symlink() {
        return Err(invalid(
            "The configuration snapshot source must be an ordinary directory.",
        ));
    }
    let _writes = lock_directory_writes(root)?;
    let mut files = Vec::new();
    let mut total = 0u64;
    for (count, entry) in fs::read_dir(os_path(root))?.enumerate() {
        if count >= MAX_SCAN {
            return Err(invalid(
                "The configuration directory exceeds its snapshot entry limit.",
            ));
        }
        let entry = entry?;
        let name = PathBuf::from(entry.file_name());
        if !is_json(&name) || is_archive(&name) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            return Err(invalid(
                "A JSON configuration entry is a link; no backup was replaced.",
            ));
        }
        if !kind.is_file() {
            continue;
        }
        if files.len() == MAX_FILES {
            return Err(invalid(
                "The configuration snapshot contains too many files.",
            ));
        }
        let bytes = read_entry(&entry.path(), MAX_FILE)?
            .ok_or_else(|| invalid("A configuration entry disappeared during backup."))?;
        total = total
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| invalid("The configuration snapshot size overflowed."))?;
        if total > MAX_TOTAL {
            return Err(invalid(
                "The configuration snapshot exceeds its byte limit.",
            ));
        }
        files.push(Entry {
            name,
            content: STANDARD.encode(bytes),
        });
    }
    if !reference.matches_path(root)? {
        return Err(invalid(
            "The configuration directory was replaced during backup.",
        ));
    }
    files.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(Snapshot {
        version: VERSION,
        files,
    })
}

fn load_backup(backup: &Path) -> io::Result<Option<Snapshot>> {
    match fs::symlink_metadata(os_path(backup)) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(invalid(
                "The configuration backup is not an ordinary directory.",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    }
    let _writes = lock_directory_writes(backup)?;
    let path = backup.join(SNAPSHOT);
    let store = JsonStore::<Snapshot>::open(&path, MAX_DOCUMENT, Snapshot::default())?;
    if store.recovery()?.is_some() {
        return Err(invalid(
            "The configuration backup has pending recovery data; it was not bypassed.",
        ));
    }
    let snapshot = match read_entry(&path, MAX_DOCUMENT)? {
        Some(bytes) => decode::<Snapshot>(&bytes)?,
        None => collect(backup)?,
    };
    snapshot.decoded()?;
    Ok(Some(snapshot))
}

/// Preserves legacy backup files and archives the previous snapshot before replacing it.
pub fn backup(config: &Path, destination: &Path) -> io::Result<()> {
    let snapshot = collect(config)?;
    fs::create_dir_all(os_path(destination))?;
    if FileReference::open(config)?.identity() == FileReference::open(destination)?.identity() {
        return Err(invalid(
            "A configuration directory cannot be its own backup.",
        ));
    }
    let _writes = lock_directory_writes(destination)?;
    let path = destination.join(SNAPSHOT);
    let mut store = JsonStore::open(&path, MAX_DOCUMENT, Snapshot::default())?;
    if store.recovery()?.is_some() {
        return Err(invalid(
            "The configuration backup requires recovery; existing backups were kept.",
        ));
    }
    let previous = read_entry(&path, MAX_DOCUMENT)?;
    if previous.is_some() {
        store.value().decoded()?;
    }
    if previous.is_some() && store.value() == &snapshot {
        return Ok(());
    }
    if previous.is_some() {
        let review = store.recovery_snapshot(store.value().clone())?;
        store.resolve_snapshot(review, snapshot)?;
    } else {
        store.capture(&snapshot)?;
        store.save()?;
    }
    Ok(())
}

pub fn has_backup(backup: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(os_path(backup)) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(invalid(
                "The configuration backup is not an ordinary directory.",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    }
    for (count, entry) in fs::read_dir(os_path(backup))?.enumerate() {
        if count >= MAX_SCAN {
            return Err(invalid(
                "The backup directory exceeds its inspection entry limit.",
            ));
        }
        let entry = entry?;
        if is_json(&entry.path()) && !is_archive(&entry.path()) {
            let kind = entry.file_type()?;
            if kind.is_symlink() {
                return Err(invalid(
                    "A backup entry is a link; its target was not inspected.",
                ));
            }
            if kind.is_file() {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn load_request(backup: &Path, marker: &Path) -> io::Result<Option<JsonStore<Restore>>> {
    let bytes = read_entry(marker, MAX_DOCUMENT)?;
    let missing = Restore::new(Snapshot::default());
    if bytes.as_deref() == Some(b"") {
        let snapshot = load_backup(backup)?
            .ok_or_else(|| invalid("The legacy restore request has no configuration backup."))?;
        let selected = Restore::new(snapshot);
        let (mut store, review) =
            JsonStore::review_unloaded(marker, MAX_DOCUMENT, selected.clone())?;
        if store.recovery()?.is_some() {
            return Err(invalid(
                "The restore request has pending recovery data; both inputs were kept.",
            ));
        }
        store.resolve_snapshot(review, selected)?;
        return Ok(Some(store));
    }
    let store = JsonStore::open(marker, MAX_DOCUMENT, missing)?;
    if store.recovery()?.is_some() {
        return Err(invalid(
            "The restore request has pending recovery data; both inputs were kept.",
        ));
    }
    if bytes.is_none() {
        return Ok(None);
    }
    store.value().validate()?;
    Ok(Some(store))
}

/// Captures the selected backup inside the request, independent of later backup changes.
pub fn request_restore(backup: &Path, marker: &Path, restore: bool) -> io::Result<bool> {
    if !restore {
        cancel_restore(marker)?;
        return Ok(false);
    }
    let parent = marker
        .parent()
        .ok_or_else(|| invalid("The restore request has no parent."))?;
    let _writes = lock_directory_writes(parent)?;
    if load_request(backup, marker)?.is_some() {
        return Err(invalid(
            "A restore request already exists. Retry or keep the current settings explicitly.",
        ));
    }
    let Some(snapshot) = load_backup(backup)? else {
        return Ok(false);
    };
    let selected = Restore::new(snapshot);
    let mut store = JsonStore::open(marker, MAX_DOCUMENT, selected.clone())?;
    if read_entry(marker, MAX_DOCUMENT)?.is_some() {
        return Err(invalid(
            "A competing restore request appeared; it was not replaced.",
        ));
    }
    store.capture(&selected)?;
    store.save()?;
    Ok(true)
}

/// Re-arms only the retained request; it never replaces it with a newer version backup.
pub fn retry_restore(backup: &Path, marker: &Path) -> io::Result<()> {
    let parent = marker
        .parent()
        .ok_or_else(|| invalid("The restore request has no parent."))?;
    let _writes = lock_directory_writes(parent)?;
    let mut store = load_request(backup, marker)?
        .ok_or_else(|| invalid("There is no retained configuration restore request."))?;
    let mut selected = store.value().clone();
    selected.phase = Phase::Requested;
    selected.completed = 0;
    let review = store.recovery_snapshot(store.value().clone())?;
    store.resolve_snapshot(review, selected)?;
    Ok(())
}

/// Archives request objects without changing any current configuration or backup bytes.
pub fn cancel_restore(marker: &Path) -> io::Result<()> {
    let parent = marker
        .parent()
        .ok_or_else(|| invalid("The restore request has no parent."))?;
    let _writes = lock_directory_writes(parent)?;
    let store = JsonStore::review_unloaded(marker, MAX_DOCUMENT, serde_json::Value::Null)?.0;
    let recovery = store.recovery_path()?;
    for path in [&recovery, marker] {
        let reference = match FileReference::open_source(path) {
            Ok(reference) => reference,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        reference.move_at_no_replace(path, &archive_name(path, "cancelled")?)?;
    }
    Ok(())
}

/// Restores once. A started request never automatically replays after failure or restart.
pub fn restore_requested(
    backup: &Path,
    marker: &Path,
    config: Option<&Path>,
) -> io::Result<Option<usize>> {
    restore_using(backup, marker, config, |_| Ok(()))
}

fn restore_using(
    backup: &Path,
    marker: &Path,
    config: Option<&Path>,
    after_confirmed: impl Fn(usize) -> io::Result<()>,
) -> io::Result<Option<usize>> {
    let parent = marker
        .parent()
        .ok_or_else(|| invalid("The restore request has no parent."))?;
    let _requests = lock_directory_writes(parent)?;
    let Some(mut store) = load_request(backup, marker)? else {
        return Ok(None);
    };
    let request = store.value();
    if request.phase == Phase::Started {
        return Err(invalid(&format!(
            "The previous configuration restore stopped after at least {} confirmed files. It was not replayed; the retained request requires an explicit retry or cancellation. Prior inputs remain archived.",
            request.completed
        )));
    }
    let files = request.snapshot.decoded()?;
    for (_, bytes) in &files {
        decode::<serde_json::Value>(bytes)?;
    }
    let config = config.ok_or_else(|| {
        invalid("The configuration folder is unavailable; the restore request was kept.")
    })?;
    fs::create_dir_all(os_path(config))?;
    let directory = FileReference::open(config)?;
    if !directory.metadata()?.is_dir() || directory.metadata()?.file_type().is_symlink() {
        return Err(invalid(
            "The restore destination must be an ordinary configuration directory.",
        ));
    }
    let _configuration = lock_directory_writes(config)?;
    for (name, _) in &files {
        JsonStore::review_unloaded(&config.join(name), MAX_FILE, serde_json::Value::Null)?;
    }
    store.edit()?.phase = Phase::Started;
    store.save()?;
    let result = (|| {
        for (index, (name, bytes)) in files.iter().enumerate() {
            if !directory.matches_path(config)? {
                return Err(invalid(
                    "The configuration directory was replaced; restoration stopped.",
                ));
            }
            let (mut target, review) =
                JsonStore::review_unloaded(&config.join(name), MAX_FILE, serde_json::Value::Null)?;
            target.resolve_bytes(review, bytes)?;
            store.edit()?.completed = index + 1;
            after_confirmed(index + 1)?;
        }
        // Checkpoint the embedded snapshot once, not once per restored configuration file.
        store.save()?;
        let reference = FileReference::open_source(marker)?;
        reference.move_at_no_replace(marker, &archive_name(marker, "completed")?)?;
        Ok(())
    })();
    result.map_err(|error: io::Error| {
        let checkpoint = if store.is_dirty() {
            store.save().err().map(|error| {
                format!(" The confirmed-count checkpoint also could not be acknowledged: {error}.")
            })
        } else {
            None
        };
        io::Error::new(
            error.kind(),
            format!(
                "Configuration restore stopped after at least {} confirmed files: {error}.{} Prior inputs remain archived in {}. The request was retained and will not automatically replay; retry or cancel it explicitly.",
                store.value().completed,
                checkpoint.as_deref().unwrap_or(""),
                config.display()
            ),
        )
    })?;
    Ok(Some(files.len()))
}

#[cfg(test)]
mod tests;
