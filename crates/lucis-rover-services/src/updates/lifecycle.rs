use super::{
    artifacts::{Receipt, file_digest, invalid},
    valid_version,
};
use lucis_rover_platform::fs::{FileReference, open_for_update, read_bounded};
use std::{
    fs::File,
    io::{self, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    process::{Child, Command},
};

pub const LIFECYCLE_FILE: &str = "version-lifecycle.txt";
pub const LIFECYCLE_DOCUMENT: &[u8] = b"Lucis Rover version-use lease v1\n";
pub(super) const RETIRED_DOCUMENT: &[u8] = b"Lucis Rover version-use lease v1\nretired\n";

/// Retained for the application's whole process lifetime, not just its first window frames.
pub struct VersionUse {
    file: FileReference,
    root: FileReference,
}

impl VersionUse {
    /// The child retains its own leases even if the launcher exits before app initialization.
    pub fn start(&self, command: &mut Command) -> io::Result<Child> {
        lucis_rover_platform::process::spawn_retaining_files(command, &[&self.file, &self.root])
    }
}

fn resource(root: &Path, version: &str) -> io::Result<PathBuf> {
    if !valid_version(version) {
        return Err(invalid("The version-use lease has an invalid version."));
    }
    Ok(root.join("app").join(version).join(LIFECYCLE_FILE))
}

fn checked(path: &Path) -> io::Result<FileReference> {
    let reference = FileReference::open_snapshot(path)?;
    drop(reference.pin_path(path)?);
    if !reference.metadata()?.is_file()
        || read_bounded(reference.read_snapshot()?, LIFECYCLE_DOCUMENT.len() as u64)?
            != LIFECYCLE_DOCUMENT
    {
        return Err(invalid(
            "The version was retired or its lifecycle contract is unsupported or changed; its bytes were kept.",
        ));
    }
    Ok(reference)
}

/// Installed applications must acquire this before loading configuration or starting work.
/// A busy retirement resource is an explicit startup failure, never an unguarded fallback.
pub fn use_version(root: &Path, version: &str) -> io::Result<VersionUse> {
    let path = resource(root, version)?;
    let directory = path
        .parent()
        .ok_or_else(|| invalid("The version folder is unavailable."))?;
    let root_pin = FileReference::open(directory)?.pin_path(directory)?;
    if !root_pin.metadata()?.is_dir() {
        return Err(invalid(
            "The version-use root is not an ordinary directory.",
        ));
    }
    let file = checked(&path)?;
    Ok(VersionUse {
        file,
        root: root_pin,
    })
}

/// Legacy binaries lack this contract and are never automatically retired.
pub fn for_launch(root: &Path, version: &str) -> io::Result<Option<VersionUse>> {
    match use_version(root, version) {
        Ok(usage) => Ok(Some(usage)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) struct Retirement {
    file: File,
    marked: bool,
    _directory: FileReference,
    _application: Option<FileReference>,
}

impl Retirement {
    pub(super) fn mark(&mut self) -> io::Result<()> {
        if self.marked {
            return Ok(());
        }
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(RETIRED_DOCUMENT)?;
        self.file.set_len(RETIRED_DOCUMENT.len() as u64)?;
        self.file.sync_all()?;
        self.marked = true;
        Ok(())
    }
}

pub(super) fn exclusive(root: &Path, receipt: &Receipt) -> io::Result<Retirement> {
    let expected = receipt
        .usage
        .as_ref()
        .ok_or_else(|| invalid("The version has no recorded lifecycle contract."))?;
    let path = resource(root, &receipt.version)?;
    let directory = path
        .parent()
        .ok_or_else(|| invalid("The version folder is unavailable."))?;
    let directory = FileReference::open(directory)?.pin_path(directory)?;
    if directory.identity() != receipt.directory || !directory.metadata()?.is_dir() {
        return Err(invalid(
            "The version directory was replaced; all its files were kept.",
        ));
    }
    let file = open_for_update(&path)?;
    let reference = FileReference::from_file(&file)?;
    drop(reference.pin_path(&path)?);
    let bytes = read_bounded(file.try_clone()?, RETIRED_DOCUMENT.len() as u64)?;
    if reference.identity() != expected.resource
        || !file.metadata()?.is_file()
        || !(bytes == LIFECYCLE_DOCUMENT || receipt.retiring && bytes == RETIRED_DOCUMENT)
    {
        return Err(invalid(
            "The version-use resource was replaced or changed; this version was kept.",
        ));
    }
    let application = expected.application.clone();
    let path = root
        .join("app")
        .join(&receipt.version)
        .join(&application.path);
    let application = match FileReference::open_source(&path) {
        Ok(reference) => {
            drop(reference.pin_path(&path)?);
            if reference.identity() != application.identity
                || !reference.metadata()?.is_file()
                || Some(file_digest(&reference)?) != application.digest
            {
                return Err(invalid(
                    "The lifecycle-participating application was replaced or modified; all version files were kept.",
                ));
            }
            Some(reference)
        }
        Err(error) if receipt.retiring && error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    Ok(Retirement {
        file,
        marked: bytes == RETIRED_DOCUMENT,
        _directory: directory,
        _application: application,
    })
}
