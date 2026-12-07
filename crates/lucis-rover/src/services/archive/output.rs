use lucis_rover_core::error::FsError;
use lucis_rover_ops::{
    exec::{Report, StepError},
    step::{OwnedFile, Step},
};
use lucis_rover_platform::fs::{CreatedEntry, FileReference};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs::File,
    io,
    path::{Path, PathBuf},
};

struct Output {
    path: PathBuf,
    creator: CreatedEntry,
    directory: bool,
    complete: bool,
}

/// Creator handles remain outside codec/callback unwinding and never adopt existing children.
pub(crate) struct Outputs {
    entries: Vec<Output>,
    directories: BTreeMap<String, usize>,
}

impl Outputs {
    pub(crate) fn file(path: &Path) -> io::Result<Self> {
        Self::new(path, false)
    }

    pub(crate) fn directory(path: &Path) -> io::Result<Self> {
        Self::new(path, true)
    }

    fn new(path: &Path, directory: bool) -> io::Result<Self> {
        let creator = if directory {
            CreatedEntry::create_directory(path)?
        } else {
            CreatedEntry::create_file(path)?
        };
        Ok(Self {
            entries: vec![Output {
                path: path.to_path_buf(),
                creator,
                directory,
                complete: directory,
            }],
            directories: if directory {
                BTreeMap::from([(String::new(), 0)])
            } else {
                BTreeMap::new()
            },
        })
    }

    pub(crate) fn create_directory(&mut self, name: &str) -> io::Result<usize> {
        let mut parent = 0;
        let mut prefix = String::new();
        for component in name.split('/') {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(component);
            parent = if let Some(&index) = self.directories.get(&prefix) {
                index
            } else {
                let creator = self.entries[parent]
                    .creator
                    .create_directory_child(OsStr::new(component))?;
                let index = self.entries.len();
                self.entries.push(Output {
                    path: self.entries[parent].path.join(component),
                    creator,
                    directory: true,
                    complete: true,
                });
                self.directories.insert(prefix.clone(), index);
                index
            };
        }
        Ok(parent)
    }

    pub(crate) fn create_file(&mut self, name: &str) -> io::Result<usize> {
        let (parent, component) = match name.rsplit_once('/') {
            Some((parent, component)) => (self.create_directory(parent)?, component),
            None => (0, name),
        };
        let creator = self.entries[parent]
            .creator
            .create_file_child(OsStr::new(component))?;
        let index = self.entries.len();
        self.entries.push(Output {
            path: self.entries[parent].path.join(component),
            creator,
            directory: false,
            complete: false,
        });
        Ok(index)
    }

    pub(crate) fn file_mut(&mut self, index: usize) -> &mut File {
        self.entries[index].creator.file_mut()
    }

    pub(crate) fn complete(&mut self, index: usize) {
        self.entries[index].complete = true;
    }

    pub(super) fn references(&mut self) -> io::Result<Vec<(PathBuf, FileReference)>> {
        self.entries
            .iter_mut()
            .map(|output| {
                Ok((
                    output.path.clone(),
                    FileReference::from_file(output.creator.file_mut())?,
                ))
            })
            .collect()
    }

    pub(super) fn rollback(self) -> Vec<String> {
        let mut report = Report::default();
        self.finish(&mut report, true);
        report
            .warnings
            .into_iter()
            .map(|warning| {
                format!(
                    "{} {}: {}",
                    warning.action,
                    warning.path.display(),
                    warning.reason
                )
            })
            .collect()
    }

    pub(crate) fn finish(self, report: &mut Report, rollback: bool) {
        let mut retained = false;
        for (index, output) in self.entries.into_iter().enumerate().rev() {
            if rollback || !output.complete {
                match output.creator.discard() {
                    Ok(()) => continue,
                    Err(error) => report.warnings.push(diagnostic(
                        "clean up archive output",
                        &output.path,
                        &error,
                    )),
                }
            }
            let confirmed = output.creator.identity().and_then(|identity| {
                if FileReference::open(&output.path)?.identity() != identity {
                    return Err(io::Error::other(
                        "the created output was moved or replaced; its current path was not modified",
                    ));
                }
                Ok(OwnedFile {
                    path: output.path.clone(),
                    identity,
                })
            });
            match confirmed {
                Ok(file) => {
                    retained = true;
                    if index == 0 {
                        report.results.push(output.path);
                    }
                    report.undo.push(if output.directory {
                        Step::RemoveDirOwnedIfEmpty(file)
                    } else {
                        Step::TrashOwned(vec![file])
                    });
                }
                Err(error) => {
                    report.warnings.push(diagnostic(
                        "confirm archive output",
                        &output.path,
                        &error,
                    ));
                    report.uncertain_paths.push(output.path);
                    report.irreversible = true;
                }
            }
        }
        report.done = u64::from(retained);
        report.undoable = !report.undo.is_empty() && !report.irreversible;
    }
}

pub(crate) fn diagnostic(action: &'static str, path: &Path, error: &io::Error) -> StepError {
    let error = FsError::from_io(path, error);
    StepError {
        action,
        path: path.to_path_buf(),
        kind: error.kind,
        reason: format!("{}: {}", error.reason(), error.detail),
        detail: String::new(),
        holders: Vec::new(),
    }
}
