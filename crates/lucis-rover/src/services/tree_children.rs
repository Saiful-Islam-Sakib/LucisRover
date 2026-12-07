use super::{
    tasks::{self, CancelToken, Task, TaskError},
    wake::Wake,
};
use lucis_rover_core::{
    error::{FsError, FsErrorKind},
    path::os_path,
    sort::natural_cmp,
};
use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
};

struct Listed {
    paths: Vec<PathBuf>,
    skipped: Option<FsError>,
}

type ListResult = Result<Listed, FsError>;

#[derive(Default)]
struct Slot {
    paths: Option<Vec<PathBuf>>,
    task: Option<Task<ListResult>>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct ChildCache {
    slots: HashMap<PathBuf, Slot>,
}

impl ChildCache {
    pub(crate) fn children(&self, path: &Path) -> Option<&[PathBuf]> {
        self.slots.get(path).and_then(|slot| slot.paths.as_deref())
    }

    pub(crate) fn loading(&self, path: &Path) -> bool {
        self.slots.get(path).is_some_and(|slot| slot.task.is_some())
    }

    pub(crate) fn error(&self, path: &Path) -> Option<&str> {
        self.slots.get(path).and_then(|slot| slot.error.as_deref())
    }

    pub(crate) fn invalidate(&mut self) {
        self.slots.clear();
    }

    pub(crate) fn request(
        &mut self,
        path: PathBuf,
        show_hidden: bool,
        show_protected: bool,
        wake: &Wake,
    ) -> Result<(), String> {
        let directory = path.clone();
        self.request_using(&path, || {
            let cancel = CancelToken::default();
            let control = cancel.clone();
            tasks::spawn("navigation-tree", wake, cancel, move || {
                subfolders(&directory, show_hidden, show_protected, &control)
            })
        })
    }

    fn request_using(
        &mut self,
        path: &Path,
        start: impl FnOnce() -> Result<Task<ListResult>, TaskError>,
    ) -> Result<(), String> {
        let slot = self.slots.entry(path.to_path_buf()).or_default();
        if slot.task.is_some() {
            return Ok(());
        }
        slot.error = None;
        match start() {
            Ok(task) => {
                slot.task = Some(task);
                Ok(())
            }
            Err(error) => {
                let message = failure(path, error);
                slot.error = Some(message.clone());
                Err(message)
            }
        }
    }

    pub(crate) fn poll(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        for (path, slot) in &mut self.slots {
            let Some(result) = slot.task.as_mut().and_then(Task::try_take) else {
                continue;
            };
            slot.task = None;
            match result
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()))
            {
                Ok(listed) => {
                    slot.paths = Some(listed.paths);
                    slot.error = listed.skipped.map(|error| {
                        format!(
                            "Some subfolders of {} couldn't be read: {}: {error}",
                            path.display(),
                            error.path.display()
                        )
                    });
                }
                Err(error) => slot.error = Some(failure(path, error)),
            }
            if let Some(error) = &slot.error {
                notices.push(error.clone());
            }
        }
        notices
    }
}

fn failure(path: &Path, error: impl std::fmt::Display) -> String {
    format!("Couldn't load subfolders of {}: {error}", path.display())
}

fn checkpoint(path: &Path, cancel: &CancelToken) -> Result<(), FsError> {
    if cancel.is_cancelled() {
        Err(FsError {
            kind: FsErrorKind::Cancelled,
            path: path.to_path_buf(),
            detail: "The navigation-tree listing was cancelled.".into(),
        })
    } else {
        Ok(())
    }
}

fn subfolders(
    path: &Path,
    show_hidden: bool,
    show_protected: bool,
    cancel: &CancelToken,
) -> ListResult {
    checkpoint(path, cancel)?;
    let directory = fs::read_dir(os_path(path)).map_err(|error| FsError::from_io(path, &error))?;
    collect_subfolders(path, show_hidden, show_protected, cancel, directory)
}

fn collect_subfolders(
    path: &Path,
    show_hidden: bool,
    show_protected: bool,
    cancel: &CancelToken,
    directory: impl IntoIterator<Item = std::io::Result<fs::DirEntry>>,
) -> ListResult {
    use std::os::windows::fs::MetadataExt;
    const HIDDEN: u32 = 0x2;
    const SYSTEM: u32 = 0x4;
    let mut listed = Listed {
        paths: Vec::new(),
        skipped: None,
    };
    for item in directory {
        checkpoint(path, cancel)?;
        let item = match item {
            Ok(item) => item,
            Err(error) => {
                listed
                    .skipped
                    .get_or_insert_with(|| FsError::from_io(path, &error));
                continue;
            }
        };
        let child = path.join(item.file_name());
        let meta = match item.metadata() {
            Ok(meta) => meta,
            Err(error) => {
                listed
                    .skipped
                    .get_or_insert_with(|| FsError::from_io(&child, &error));
                continue;
            }
        };
        let is_dir = meta.is_dir() || (meta.is_symlink() && item.path().is_dir());
        if !is_dir {
            continue;
        }
        let attrs = meta.file_attributes();
        if attrs & HIDDEN != 0 && !show_hidden {
            continue;
        }
        if attrs & (HIDDEN | SYSTEM) == HIDDEN | SYSTEM && !show_protected {
            continue;
        }
        listed.paths.push(child);
    }
    checkpoint(path, cancel)?;
    listed.paths.sort_by(|a, b| {
        let name = |p: &PathBuf| p.file_name().map(|n| n.to_string_lossy().into_owned());
        natural_cmp(&name(a).unwrap_or_default(), &name(b).unwrap_or_default())
    });
    checkpoint(path, cancel)?;
    Ok(listed)
}

#[cfg(test)]
mod tests;
