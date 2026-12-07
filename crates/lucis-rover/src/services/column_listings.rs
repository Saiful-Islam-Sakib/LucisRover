use super::{
    operation_changes::Changes,
    tasks::{self, CancelToken, Task, TaskError},
    wake::Wake,
};
use lucis_rover_core::{
    entry::Entry,
    error::{FsError, FsErrorKind},
    path::os_path,
    sort::natural_cmp,
};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Options {
    pub(crate) hidden: bool,
    pub(crate) protected: bool,
}

pub(crate) struct Skipped {
    pub(crate) count: usize,
    pub(crate) first: FsError,
}

pub(crate) struct Listing {
    pub(crate) entries: Vec<Entry>,
    pub(crate) skipped: Option<Skipped>,
}

impl Listing {
    fn skip(&mut self, error: FsError) {
        if let Some(skipped) = &mut self.skipped {
            skipped.count += 1;
        } else {
            self.skipped = Some(Skipped {
                count: 1,
                first: error,
            });
        }
    }
}

#[derive(Clone)]
pub(crate) enum Status {
    Loading,
    Ready(Arc<Listing>),
    Failed(Arc<str>),
}

type ListResult = Result<Listing, FsError>;

struct Slot {
    options: Options,
    task: Option<Task<ListResult>>,
    status: Status,
    wanted: bool,
}

pub(crate) struct PaneListing {
    pub(crate) tab: u64,
    pub(crate) generation: u64,
    pub(crate) path: PathBuf,
}

#[derive(Default)]
pub(crate) struct ColumnCache {
    lists: HashMap<PathBuf, Slot>,
    observed: HashMap<u64, (u64, PathBuf)>,
}

impl ColumnCache {
    pub(crate) fn begin_frame(&mut self, panes: &[PaneListing]) {
        let mut changed = Changes::default();
        let mut observed = HashMap::new();
        for pane in panes {
            let current = (pane.generation, pane.path.clone());
            if self.observed.get(&pane.tab) != Some(&current) {
                changed.include(&pane.path);
            }
            observed.insert(pane.tab, current);
        }
        self.observed = observed;
        self.invalidate_related(&changed);
        for slot in self.lists.values_mut() {
            slot.wanted = false;
        }
        self.poll();
    }

    pub(crate) fn end_frame(&mut self) {
        self.lists.retain(|_, slot| slot.wanted);
    }

    pub(crate) fn invalidate(&mut self) {
        self.lists.clear();
    }

    pub(crate) fn invalidate_related(&mut self, changes: &Changes) {
        self.lists.retain(|path, _| !changes.affects(path));
    }

    pub(crate) fn request(&mut self, path: &Path, options: Options, wake: &Wake) -> Status {
        self.request_using(path, options, || {
            let path = path.to_path_buf();
            let cancel = CancelToken::default();
            let control = cancel.clone();
            tasks::spawn("column-listing", wake, cancel, move || {
                list_folder(&path, options, &control)
            })
        })
    }

    fn request_using(
        &mut self,
        path: &Path,
        options: Options,
        start: impl FnOnce() -> Result<Task<ListResult>, TaskError>,
    ) -> Status {
        if self
            .lists
            .get(path)
            .is_some_and(|slot| slot.options != options)
        {
            self.lists.remove(path);
        }
        let slot = self.lists.entry(path.to_path_buf()).or_insert_with(|| {
            let (task, status) = match start() {
                Ok(task) => (Some(task), Status::Loading),
                Err(error) => (None, Status::Failed(error.to_string().into())),
            };
            Slot {
                options,
                task,
                status,
                wanted: true,
            }
        });
        slot.wanted = true;
        slot.status.clone()
    }

    fn poll(&mut self) {
        for slot in self.lists.values_mut() {
            if let Some(result) = slot.task.as_mut().and_then(Task::try_take) {
                slot.task = None;
                slot.status = match result {
                    Ok(Ok(listing)) => Status::Ready(Arc::new(listing)),
                    Ok(Err(error)) => Status::Failed(error.to_string().into()),
                    Err(error) => Status::Failed(error.to_string().into()),
                };
            }
        }
    }
}

fn checkpoint(path: &Path, cancel: &CancelToken) -> Result<(), FsError> {
    if cancel.is_cancelled() {
        Err(FsError {
            kind: FsErrorKind::Cancelled,
            path: path.to_path_buf(),
            detail: "The column listing was cancelled.".into(),
        })
    } else {
        Ok(())
    }
}

fn list_folder(path: &Path, options: Options, cancel: &CancelToken) -> ListResult {
    checkpoint(path, cancel)?;
    let directory =
        std::fs::read_dir(os_path(path)).map_err(|error| FsError::from_io(path, &error))?;
    collect_entries(path, options, cancel, directory)
}

fn collect_entries(
    path: &Path,
    options: Options,
    cancel: &CancelToken,
    directory: impl IntoIterator<Item = std::io::Result<std::fs::DirEntry>>,
) -> ListResult {
    let mut listing = Listing {
        entries: Vec::new(),
        skipped: None,
    };
    for item in directory {
        checkpoint(path, cancel)?;
        match item {
            Ok(item) => match Entry::from_dir_entry_in(&item, path) {
                Ok(entry) => {
                    if (options.hidden || !entry.hidden)
                        && (options.protected || !(entry.hidden && entry.system))
                    {
                        listing.entries.push(entry);
                    }
                }
                Err(error) => listing.skip(FsError::from_io(&path.join(item.file_name()), &error)),
            },
            Err(error) => listing.skip(FsError::from_io(path, &error)),
        }
    }
    checkpoint(path, cancel)?;
    listing.entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| natural_cmp(&a.sort_name, &b.sort_name))
    });
    checkpoint(path, cancel)?;
    Ok(listing)
}

#[cfg(test)]
mod tests;
