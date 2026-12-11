use super::{
    listing_changes::{ListingRevisions, PaneListing},
    operation_changes::Changes,
    tasks::{self, CancelToken, Task, TaskError},
    wake::Wake,
};
use lucis_rover_platform::shell_images::{Image, ShellImages};
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::Arc,
};

const WORKERS: usize = 2;
const MAX_QUEUE: usize = 400;
const MAX_CACHED: usize = 1500;
const MAX_BYTES: usize = 128 * 1024 * 1024;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Key {
    Ext(String),
    File(PathBuf),
    Thumb(PathBuf, u32),
}

impl Key {
    fn path(&self) -> Option<&Path> {
        match self {
            Self::Ext(_) => None,
            Self::File(path) | Self::Thumb(path, _) => Some(path),
        }
    }
}

#[derive(Clone)]
pub(crate) struct Ticket(Arc<CancelToken>);

impl Ticket {
    fn new() -> Self {
        Self(Arc::new(CancelToken::default()))
    }
}

struct Slot {
    ticket: Ticket,
    complete: bool,
    bytes: usize,
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.ticket.0.cancel();
    }
}

type ImageResult = Result<Option<Image>, String>;

struct Worker {
    key: Key,
    ticket: Ticket,
    task: Task<ImageResult>,
}

pub(crate) struct Loaded {
    pub(crate) key: Key,
    pub(crate) ticket: Ticket,
    pub(crate) image: Image,
}

#[derive(Default)]
pub(crate) struct Update {
    pub(crate) images: Vec<Loaded>,
    pub(crate) errors: Vec<String>,
}

#[derive(Default)]
pub(crate) struct Loader {
    slots: HashMap<Key, Slot>,
    queued: VecDeque<Key>,
    workers: Vec<Worker>,
    completed: usize,
    bytes: usize,
    halted: bool,
    revisions: ListingRevisions,
}

impl Loader {
    pub(crate) fn busy(&self) -> bool {
        !self.workers.is_empty() || !self.queued.is_empty()
    }

    pub(crate) fn contains(&self, key: &Key) -> bool {
        self.slots.contains_key(key)
    }

    pub(crate) fn is_current(&self, key: &Key, ticket: &Ticket) -> bool {
        self.slots
            .get(key)
            .is_some_and(|slot| Arc::ptr_eq(&slot.ticket.0, &ticket.0) && !ticket.0.is_cancelled())
    }

    pub(crate) fn observe<'a>(&mut self, panes: impl IntoIterator<Item = &'a PaneListing>) {
        let changed = self.revisions.update(panes);
        self.invalidate_related(&changed);
    }

    pub(crate) fn clear(&mut self) {
        self.slots.clear();
        self.queued.clear();
        self.completed = 0;
        self.bytes = 0;
        self.halted = false;
    }

    pub(crate) fn invalidate_related(&mut self, changes: &Changes) {
        if changes.paths().next().is_none() {
            return;
        }
        self.halted = false;
        self.slots
            .retain(|key, _| !key.path().is_some_and(|path| changes.affects(path)));
        self.queued.retain(|key| self.slots.contains_key(key));
        self.recount();
    }

    pub(crate) fn update(&mut self, wanted: impl IntoIterator<Item = Key>, wake: &Wake) -> Update {
        self.update_using(wanted, wake, start)
    }

    fn update_using(
        &mut self,
        wanted: impl IntoIterator<Item = Key>,
        wake: &Wake,
        mut spawn: impl FnMut(&Key, CancelToken, &Wake) -> Result<Task<ImageResult>, TaskError>,
    ) -> Update {
        let mut update = Update::default();
        self.collect(&mut update);
        if self.halted {
            return update;
        }
        for key in wanted {
            if self.slots.contains_key(&key) {
                continue;
            }
            self.slots.insert(
                key.clone(),
                Slot {
                    ticket: Ticket::new(),
                    complete: false,
                    bytes: 0,
                },
            );
            self.queued.push_back(key);
            if self.queued.len() > MAX_QUEUE
                && let Some(oldest) = self.queued.pop_front()
            {
                self.slots.remove(&oldest);
            }
        }
        while self.workers.len() < WORKERS {
            let Some(key) = self.queued.pop_back() else {
                break;
            };
            let Some(slot) = self.slots.get(&key) else {
                continue;
            };
            let ticket = slot.ticket.clone();
            match spawn(&key, ticket.0.as_ref().clone(), wake) {
                Ok(task) => self.workers.push(Worker { key, ticket, task }),
                Err(error) => {
                    self.halted = true;
                    self.queued.clear();
                    self.slots.retain(|_, slot| slot.complete);
                    update
                        .errors
                        .push(format!("Icons paused. Refresh to retry. {error}"));
                    break;
                }
            }
        }
        update
    }

    fn collect(&mut self, update: &mut Update) {
        let mut index = 0;
        while index < self.workers.len() {
            let Some(result) = self.workers[index].task.try_take() else {
                index += 1;
                continue;
            };
            let Worker { key, ticket, .. } = self.workers.swap_remove(index);
            if !self.is_current(&key, &ticket) {
                if let Err(error) = result {
                    update.errors.push(error.to_string());
                }
                continue;
            }
            let result = result.unwrap_or_else(|error| Err(error.to_string()));
            let bytes = result
                .as_ref()
                .ok()
                .and_then(Option::as_ref)
                .map_or(0, Image::byte_len);
            if self.completed >= MAX_CACHED || self.bytes.saturating_add(bytes) > MAX_BYTES {
                // In-flight requests are invalidated with the textures, not allowed to
                // repopulate an evicted generation when they eventually return.
                self.slots.retain(|cached, _| cached == &key);
                self.queued.clear();
                self.recount();
            }
            if let Some(slot) = self.slots.get_mut(&key) {
                slot.complete = true;
                slot.bytes = bytes;
            }
            self.completed += 1;
            self.bytes += bytes;
            match result {
                Ok(Some(image)) => update.images.push(Loaded { key, ticket, image }),
                Ok(None) => {}
                Err(error) => {
                    let name = match &key {
                        Key::Ext(ext) => format!(".{ext}"),
                        Key::File(path) | Key::Thumb(path, _) => path.display().to_string(),
                    };
                    update
                        .errors
                        .push(format!("Couldn't load the shell image for {name}: {error}"));
                }
            }
        }
    }

    fn recount(&mut self) {
        self.completed = self.slots.values().filter(|slot| slot.complete).count();
        self.bytes = self.slots.values().map(|slot| slot.bytes).sum();
    }
}

fn start(key: &Key, cancel: CancelToken, wake: &Wake) -> Result<Task<ImageResult>, TaskError> {
    let key = key.clone();
    let control = cancel.clone();
    tasks::spawn("shell-image", wake, cancel, move || {
        if control.is_cancelled() {
            return Ok(None);
        }
        let shell = ShellImages::new()
            .map_err(|error| format!("Couldn't initialize shell image extraction: {error}"))?;
        if control.is_cancelled() {
            return Ok(None);
        }
        let image = match &key {
            Key::Ext(ext) => shell.extension_icon(ext),
            Key::File(path) => shell.file_icon(path),
            Key::Thumb(path, size) => shell.thumbnail(path, *size),
        }
        .map_err(|error| error.to_string())?;
        if control.is_cancelled() {
            return Ok(None);
        }
        Ok(image)
    })
}

#[cfg(test)]
mod tests;
