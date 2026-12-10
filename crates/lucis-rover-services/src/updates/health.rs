use super::{artifacts::invalid, for_launch, valid_version};
use lucis_rover_platform::fs::FileReference;
use std::{ffi::OsStr, io, path::Path};

const MARKER: &str = ".started-ok";

fn directory(root: &Path, version: &str) -> io::Result<FileReference> {
    if !valid_version(version) {
        return Err(invalid(
            "The startup acknowledgment has an invalid version.",
        ));
    }
    let root_reference = FileReference::open(root)?.pin_path(root)?;
    root_reference
        .open_child(OsStr::new("app"))?
        .open_child(OsStr::new(version))
}

fn acknowledged(directory: &FileReference) -> io::Result<bool> {
    let marker = match directory.open_child(OsStr::new(MARKER)) {
        Ok(marker) => marker,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let metadata = marker.metadata()?;
    if !metadata.is_file() || metadata.len() != 0 {
        return Err(invalid(
            "The startup health marker is not an ordinary empty file; its contents were kept.",
        ));
    }
    Ok(true)
}

pub fn startup_acknowledged(root: &Path, version: &str) -> io::Result<bool> {
    acknowledged(&directory(root, version)?)
}

pub fn acknowledge_startup(root: &Path, version: &str) -> io::Result<()> {
    let _usage = for_launch(root, version)?;
    let directory = directory(root, version)?;
    if acknowledged(&directory)? {
        return Ok(());
    }
    match directory.create_file_child(OsStr::new(MARKER)) {
        Ok(created) => {
            drop(created);
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            if acknowledged(&directory)? {
                Ok(())
            } else {
                Err(invalid(
                    "The competing startup acknowledgment disappeared; no replacement was written.",
                ))
            }
        }
        Err(error) => Err(error),
    }
}
