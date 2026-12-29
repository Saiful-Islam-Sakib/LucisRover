//! Configuration files shared by every window and process: saves merge, damaged files are kept aside.

use super::json::{ItemKeys, JsonStore, merge_values};
use lucis_rover_core::tasks::{self, CancelToken, Task, Wake};
use serde::{Serialize, de::DeserializeOwned};
use std::path::{Path, PathBuf};

pub(crate) fn check_version(version: u32, supported: u32) -> Result<(), String> {
    if version > supported {
        Err(format!(
            "Configuration version {version} is newer than supported version {supported}. The original file was kept."
        ))
    } else {
        Ok(())
    }
}

enum Finished<T> {
    Saved(JsonStore<T>, Result<(), String>),
}

pub(crate) struct Configuration<T: Send + 'static> {
    name: &'static str,
    path: Option<PathBuf>,
    store: Option<JsonStore<T>>,
    task: Option<Task<Finished<T>>>,
    pending: Option<T>,
    blocked: bool,
    error: Option<String>,
    notice: Option<String>,
    /// The value a running save started from, to put edits made meanwhile on top of its result.
    saving: Option<T>,
    /// The value the owner last gave, and what it became with other processes' changes.
    reloaded: Option<(T, T)>,
    /// Lists merged item by item; every other list is taken whole.
    lists: ItemKeys,
}

impl<T> Configuration<T>
where
    T: Clone + PartialEq + DeserializeOwned + Serialize + Send + 'static,
{
    pub(crate) fn load(
        root: Option<&Path>,
        name: &'static str,
        limit: u64,
        missing: T,
        normalize: fn(T) -> Result<T, String>,
    ) -> (Self, T) {
        let path = root.map(|root| root.join(name));
        let mut owner = Self {
            name,
            path,
            store: None,
            task: None,
            pending: None,
            blocked: false,
            error: None,
            notice: None,
            saving: None,
            reloaded: None,
            lists: &[],
        };
        let result: Result<T, String> = (|| {
            let path = owner.path.as_deref().ok_or_else(|| {
                "The configuration folder is unavailable; nothing can be saved.".to_owned()
            })?;
            let (store, notice) = JsonStore::open_recovering(path, limit, missing.clone())
                .map_err(|e| e.to_string())?;
            // The notice already names the file.
            owner.notice = notice;
            let value = normalize(store.value().clone())?;
            owner.store = Some(store);
            owner.capture(&value);
            Ok(value)
        })();
        let value = match result {
            Ok(value) => value,
            Err(mut error) => {
                let fallback = match normalize(missing.clone()) {
                    Ok(value) => value,
                    Err(fallback) => {
                        error.push_str(&format!(
                            " The initial in-memory state is also invalid: {fallback}"
                        ));
                        missing
                    }
                };
                owner.blocked = true;
                owner.fail(error);
                fallback
            }
        };
        (owner, value)
    }

    /// Merges these lists item by item, keyed by item identity, when windows save at once.
    pub(crate) fn merging_items(mut self, lists: ItemKeys) -> Self {
        self.lists = lists;
        self.store = self.store.take().map(|store| store.merging_items(lists));
        self
    }

    #[cfg(test)]
    pub(crate) fn fail_for_test(&mut self, error: &str) {
        self.fail(error.to_owned());
    }

    fn fail(&mut self, error: String) {
        if self.error.as_ref() != Some(&error) {
            self.notice = Some(format!("{}: {error}", self.name));
        }
        self.error = Some(error);
    }

    pub(crate) fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub(crate) fn take_notice(&mut self) -> Option<String> {
        self.notice.take()
    }

    #[cfg(test)]
    pub(crate) fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub(crate) fn name(&self) -> &'static str {
        self.name
    }

    pub(crate) fn busy(&self) -> bool {
        self.task.is_some()
    }

    pub(crate) fn pending(&self) -> bool {
        self.busy()
            || self.error.is_some()
            || self.pending.is_some()
            || self.store.as_ref().is_some_and(JsonStore::is_dirty)
    }

    pub(crate) fn capture(&mut self, value: &T) {
        if self.busy() {
            self.pending = self
                .store
                .as_ref()
                .is_none_or(|store| store.value() != value)
                .then(|| value.clone());
        } else if let Some(store) = &mut self.store
            && let Err(error) = store.capture(value)
        {
            self.fail(error.to_string());
        }
    }

    /// Closing without saving: drops this window's unsaved changes and stops writing the
    /// file, leaving it on disk exactly as it is. Does nothing while a save is running.
    pub(crate) fn abandon(&mut self) {
        if self.busy() {
            return;
        }
        self.store = None;
        self.pending = None;
        self.blocked = false;
        self.error = None;
    }

    pub(crate) fn retry(&mut self) {
        if !self.blocked {
            self.error = None;
        }
    }

    /// Starts saving unsaved changes. A failed save is tried again on the next call; its error is
    /// reported once, when it first appears or changes.
    pub(crate) fn save(&mut self, wake: &Wake) {
        if self.busy() || self.blocked {
            return;
        }
        let Some(mut store) = self
            .store
            .as_ref()
            .filter(|store| store.is_dirty())
            .cloned()
        else {
            return;
        };
        self.saving = Some(store.value().clone());
        self.start(wake, move || {
            let result = match store.save() {
                // Another process is saving: this one stays unsaved and tries again next time.
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => Ok(()),
                result => result.map_err(|error| error.to_string()),
            };
            Finished::Saved(store, result)
        });
    }

    /// Loads the file if another process saved it and this one has nothing unsaved.
    pub(crate) fn refresh(&mut self) {
        if self.busy() {
            return;
        }
        let Some(store) = &mut self.store else {
            return;
        };
        let before = store.value().clone();
        // A file that can't be read now is dealt with by the next save.
        if let Ok(true) = store.refresh() {
            store.take_reloaded();
            self.reloaded = Some((before, store.value().clone()));
        }
    }

    /// After other processes' changes were merged in or loaded: the value the owner should show,
    /// with the owner's `current` changes since it last gave a value kept on top.
    pub(crate) fn take_reloaded(&mut self, current: &T) -> Option<T> {
        let (given, merged) = self.reloaded.take()?;
        let value = merge_values(&given, current, &merged, self.lists).unwrap_or(merged);
        self.capture(&value);
        Some(value)
    }

    pub(crate) fn save_confirmed(&mut self, value: &T) -> Result<(), String> {
        self.capture(value);
        let result = if self.blocked {
            Err(self
                .error
                .clone()
                .unwrap_or_else(|| "This file can't be saved.".into()))
        } else if self.busy() {
            Err("Wait for the configuration task to finish before confirming this write.".into())
        } else if let Some(store) = &mut self.store {
            store.save().map_err(|error| error.to_string())
        } else {
            Err("The configuration store is unavailable; live changes were retained.".into())
        };
        match &result {
            Ok(()) => self.error = None,
            Err(error) => self.fail(error.clone()),
        }
        result
    }

    fn start(&mut self, wake: &Wake, work: impl FnOnce() -> Finished<T> + Send + 'static) {
        match tasks::spawn(
            format!("config-{}", self.name),
            wake,
            CancelToken::default(),
            work,
        ) {
            Ok(task) => self.task = Some(task),
            Err(error) => self.fail(error.to_string()),
        }
    }

    pub(crate) fn poll(&mut self) {
        let Some(outcome) = self.task.as_mut().and_then(Task::try_outcome) else {
            return;
        };
        self.task = None;
        let mut errors = Vec::new();
        match outcome.result {
            Ok(Finished::Saved(mut store, result)) => {
                let started = self.saving.take();
                if store.take_reloaded() {
                    let merged = store.value().clone();
                    let pending = self.pending.take();
                    // Edits captured while the save ran go on top of its merged result.
                    let merged = match (&started, &pending) {
                        (Some(started), Some(pending)) => {
                            merge_values(started, pending, &merged, self.lists).unwrap_or(merged)
                        }
                        _ => merged,
                    };
                    let given = pending.or(started).unwrap_or_else(|| merged.clone());
                    self.pending = Some(merged.clone());
                    self.reloaded = Some((given, merged));
                }
                self.store = Some(store);
                if let Err(error) = result {
                    errors.push(error);
                } else {
                    self.error = None;
                }
            }
            Err(error) => {
                errors.push(format!(
                    "{error}. The save is unconfirmed; it is tried again with the next change."
                ));
            }
        }
        if let Some(value) = self.pending.take() {
            self.capture(&value);
        }
        if let Some(error) = outcome.exit_error {
            errors.push(error.to_string());
        }
        if !errors.is_empty() {
            self.fail(errors.join("\n"));
        }
    }
}

impl<T: Send + 'static> Drop for Configuration<T> {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            eprintln!(
                "Application exit bypassed {} configuration completion; publication or recovery is unconfirmed.",
                self.name
            );
            task.detach();
        }
    }
}

#[cfg(test)]
mod tests;
