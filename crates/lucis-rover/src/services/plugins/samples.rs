use super::SAMPLES;
use lucis_rover_ops::osfs;
use lucis_rover_platform::fs::{CreatedEntry, FileReference};
use std::{
    collections::HashSet,
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    path::{Path, PathBuf},
};

#[derive(Clone, Debug, Default)]
pub(crate) struct InstallReport {
    pub(crate) installed: Vec<String>,
    pub(crate) preserved: Vec<String>,
}

impl InstallReport {
    pub(crate) fn summary(&self) -> String {
        let mut text = format!("Installed {} new sample plugin(s).", self.installed.len());
        if !self.preserved.is_empty() {
            text.push_str(&format!(
                " Existing entries and their enabled settings were kept unchanged: {}.",
                self.preserved.join(", ")
            ));
        }
        text
    }
}

#[derive(Debug)]
pub(crate) struct InstallFailure {
    pub(crate) report: InstallReport,
    pub(crate) message: String,
}

impl std::fmt::Display for InstallFailure {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "Sample installation failed: {}\n{}",
            self.message,
            self.report.summary()
        )
    }
}

impl std::error::Error for InstallFailure {}

pub(crate) fn install_samples_in(
    root: &Path,
    receipt: impl FnMut(&InstallReport) -> Result<(), String>,
) -> Result<InstallReport, InstallFailure> {
    install_notifying(root, |_, file, bytes| file.write_all(bytes), receipt)
}

#[cfg(test)]
pub(super) fn install_using(
    root: &Path,
    write: impl FnMut(&Path, &mut File, &[u8]) -> io::Result<()>,
) -> Result<InstallReport, InstallFailure> {
    install_notifying(root, write, |_| Ok(()))
}

fn install_notifying(
    root: &Path,
    mut write: impl FnMut(&Path, &mut File, &[u8]) -> io::Result<()>,
    mut receipt: impl FnMut(&InstallReport) -> Result<(), String>,
) -> Result<InstallReport, InstallFailure> {
    let mut report = InstallReport::default();
    if let Err(error) = osfs::create_dir_all(root) {
        return Err(InstallFailure {
            report,
            message: format!("Couldn't create {}: {error}", root.display()),
        });
    }
    let mut seen = HashSet::new();
    for &(id, _, _) in SAMPLES {
        if !seen.insert(id) {
            continue;
        }
        match install_package(root, id, &mut write) {
            Ok(true) => report.installed.push(id.into()),
            Ok(false) => report.preserved.push(id.into()),
            Err(message) => return Err(InstallFailure { report, message }),
        }
        if let Err(message) = receipt(&report) {
            return Err(InstallFailure { report, message });
        }
    }
    Ok(report)
}

fn install_package(
    root: &Path,
    id: &str,
    write: &mut impl FnMut(&Path, &mut File, &[u8]) -> io::Result<()>,
) -> Result<bool, String> {
    let path = root.join(id);
    let creator = match CreatedEntry::create_directory(&path) {
        Ok(creator) => creator,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => return Ok(false),
        Err(error) => {
            return match osfs::symlink_metadata(&path) {
                Ok(_) => Ok(false),
                Err(inspection) => {
                    let mut message = format!("Couldn't create {}: {error}", path.display());
                    if inspection.kind() != io::ErrorKind::NotFound {
                        message.push_str(&format!(
                            "\nCouldn't inspect the existing entry: {inspection}"
                        ));
                    }
                    Err(message)
                }
            };
        }
    };
    let mut package = Package {
        entries: vec![(path.clone(), creator)],
        kept: false,
    };
    let result = (|| {
        for &(_, name, bytes) in SAMPLES.iter().filter(|sample| sample.0 == id) {
            let creator = package.entries[0].1.create_file_child(OsStr::new(name))?;
            let index = package.entries.len();
            package.entries.push((path.join(name), creator));
            let (path, creator) = &mut package.entries[index];
            write(path, creator.file_mut(), bytes)?;
        }
        for (path, creator) in &package.entries {
            if creator.identity()? != FileReference::open(path)?.identity() {
                return Err(io::Error::other(
                    "the new package was moved or replaced; its current path was not modified",
                ));
            }
        }
        Ok(())
    })();
    match result {
        Ok(()) => {
            package.kept = true;
            Ok(true)
        }
        Err(error) => {
            let mut message = format!("Couldn't install {id}: {error}");
            for error in package.rollback() {
                message.push('\n');
                message.push_str(&error);
            }
            Err(message)
        }
    }
}

struct Package {
    entries: Vec<(PathBuf, CreatedEntry)>,
    kept: bool,
}

impl Package {
    fn rollback(&mut self) -> Vec<String> {
        let mut errors = Vec::new();
        for (path, creator) in self.entries.drain(..).rev() {
            if let Err(error) = creator.discard() {
                errors.push(format!("Couldn't clean up owned sample output {}: {error}. Inspect remaining files before retrying.", path.display()));
            }
        }
        errors
    }
}

impl Drop for Package {
    fn drop(&mut self) {
        if !self.kept {
            for error in self.rollback() {
                eprintln!("{error}");
            }
        }
    }
}
