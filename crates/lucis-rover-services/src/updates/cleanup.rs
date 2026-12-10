use super::{
    artifacts::{Artifacts, Receipt, file_digest, invalid, pin_directory, pin_parents},
    valid_version,
};
use lucis_rover_platform::fs::FileReference;
use std::{io, path::Path};

#[derive(Default, Debug)]
pub struct Cleanup {
    pub removed: Vec<String>,
    pub notes: Vec<String>,
}

impl Cleanup {
    pub(super) fn note(&mut self, message: String) {
        if self.notes.len() < 12 {
            self.notes.push(message);
        } else if self.notes.len() == 12 {
            self.notes.push("Further update cleanup diagnostics were omitted; retained inputs were not replaced.".to_owned());
        }
    }
}

pub(super) fn clean_tree(
    root: &Path,
    receipt: &mut Receipt,
    result: &mut Cleanup,
) -> io::Result<bool> {
    let directory = match FileReference::open(root) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(error) => return Err(error),
    };
    if directory.identity() != receipt.directory {
        result.note(format!(
            "The update directory {} was replaced; it was kept.",
            root.display()
        ));
        return Ok(false);
    }
    let root_pin = pin_directory(root, Some(receipt.directory))?;
    let entries = receipt.entries.clone();
    let directories = entries
        .iter()
        .filter(|entry| entry.directory)
        .map(|entry| (entry.path.as_path(), entry.identity))
        .collect();
    let mut remaining = Vec::new();
    for entry in entries.iter().rev() {
        let path = root.join(&entry.path);
        let removed = (|| {
            let _parents = pin_parents(root, entry, &directories)?;
            let reference = match FileReference::open_source(&path) {
                Ok(reference) => reference,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
                Err(error) => return Err(error),
            };
            drop(reference.pin_path(&path)?);
            if reference.identity() != entry.identity
                || reference.metadata()?.is_dir() != entry.directory
            {
                return Err(invalid(
                    "The created entry was replaced; the current entry was kept.",
                ));
            }
            if !entry.directory && Some(file_digest(&reference)?) != entry.digest {
                return Err(invalid(
                    "The created file was modified; its current bytes were kept.",
                ));
            }
            reference.remove_at(&path)
        })();
        if let Err(error) = removed {
            result.note(format!("Kept update entry {}: {error}", path.display()));
            remaining.push(entry.clone());
        }
    }
    remaining.reverse();
    receipt.entries = remaining;
    drop(root_pin);
    if !receipt.entries.is_empty() {
        return Ok(false);
    }
    match directory.remove_at(root) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::DirectoryNotEmpty => {
            result.note(format!(
                "Preserved untracked contents in {}.",
                root.display()
            ));
            Ok(true)
        }
        Err(error) => Err(error),
    }
}

/// Cleans only producer-receipted staging and requested versions. Unknown/edited data stays.
/// The caller must retain exclusive lifecycle guards for requested installed versions.
pub fn cleanup(root: &Path, versions: &[String]) -> io::Result<Cleanup> {
    let mut artifacts = Artifacts::open(root)?;
    let mut result = Cleanup::default();
    for version in versions {
        if !valid_version(version) {
            return Err(invalid("An update cleanup version is invalid."));
        }
        if !artifacts
            .store
            .value()
            .receipts
            .iter()
            .any(|receipt| receipt.version == *version && receipt.ready)
        {
            result.note(format!(
                "Version {version} has no producer receipt; its legacy or foreign files were kept."
            ));
        }
    }
    for index in (0..artifacts.store.value().receipts.len()).rev() {
        let mut receipt = artifacts.store.value().receipts[index].clone();
        let destination = artifacts.root.join("app").join(&receipt.version);
        let at_destination = match FileReference::open(&destination) {
            Ok(directory) => directory.identity() == receipt.directory,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(error),
        };
        let retiring = at_destination && versions.contains(&receipt.version) && receipt.ready;
        if at_destination && !retiring {
            continue;
        }
        if !at_destination && receipt.published {
            result.note(format!(
                "Published version {} was moved or replaced; its current paths were kept.",
                receipt.version
            ));
            continue;
        }
        let path = if retiring {
            destination
        } else {
            artifacts.root.join("app").join(&receipt.stage)
        };
        if clean_tree(&path, &mut receipt, &mut result)? {
            if retiring {
                result.removed.push(receipt.version);
            }
            artifacts.forget(index)?;
        } else {
            artifacts.store.edit()?.receipts[index] = receipt;
            artifacts.save()?;
        }
    }
    Ok(result)
}
