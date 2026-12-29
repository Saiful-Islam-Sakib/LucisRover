//! Revisioned configuration publication with retained inputs and explicit recovery.

use super::json::{JsonStore, RecoverySnapshot, ResolutionFiles, merge_values};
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
    Reviewed(Result<(JsonStore<T>, RecoverySnapshot<T>), String>),
    Resolved(JsonStore<T>, Result<ResolutionFiles, String>),
}

pub(crate) struct Configuration<T: Send + 'static> {
    name: &'static str,
    path: Option<PathBuf>,
    limit: u64,
    store: Option<JsonStore<T>>,
    task: Option<Task<Finished<T>>>,
    pending: Option<T>,
    review: Option<(JsonStore<T>, RecoverySnapshot<T>)>,
    blocked: bool,
    error: Option<String>,
    notice: Option<String>,
    preserved: Vec<PathBuf>,
    /// Shared with other processes: saves merge their changes, damaged files are kept aside.
    shared: bool,
    /// The value a running save started from, to put edits made meanwhile on top of its result.
    saving: Option<T>,
    /// The value the owner last gave, and what it became with other processes' changes.
    reloaded: Option<(T, T)>,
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
        Self::load_with(root, name, limit, missing, normalize, false)
    }

    /// For files other windows and processes save too (settings, bookmarks and the like).
    pub(crate) fn load_shared(
        root: Option<&Path>,
        name: &'static str,
        limit: u64,
        missing: T,
        normalize: fn(T) -> Result<T, String>,
    ) -> (Self, T) {
        Self::load_with(root, name, limit, missing, normalize, true)
    }

    fn load_with(
        root: Option<&Path>,
        name: &'static str,
        limit: u64,
        missing: T,
        normalize: fn(T) -> Result<T, String>,
        shared: bool,
    ) -> (Self, T) {
        let path = root.map(|root| root.join(name));
        let mut owner = Self {
            name,
            path,
            limit,
            store: None,
            task: None,
            pending: None,
            review: None,
            blocked: false,
            error: None,
            notice: None,
            preserved: Vec::new(),
            shared,
            saving: None,
            reloaded: None,
        };
        let result: Result<T, String> = (|| {
            let path = owner.path.as_deref().ok_or_else(|| {
                "The configuration folder is unavailable; nothing can be saved.".to_owned()
            })?;
            let store = if shared {
                let (store, notice) = JsonStore::open_recovering(path, limit, missing.clone())
                    .map_err(|e| e.to_string())?;
                owner.notice = notice.map(|notice| format!("{name}: {notice}"));
                store
            } else {
                JsonStore::open(path, limit, missing.clone()).map_err(|e| e.to_string())?
            };
            let value = normalize(store.value().clone())?;
            match store.recovery() {
                Ok(None) => {}
                Ok(Some(_)) => {
                    owner.blocked = true;
                    owner.fail("A recovery snapshot exists. Review it before saving; both files were kept.".into());
                }
                Err(error) => {
                    owner.blocked = true;
                    owner.fail(format!(
                        "The recovery snapshot couldn't be read: {error}. Both files were kept."
                    ));
                }
            }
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

    pub(crate) fn reviewing(&self) -> bool {
        self.review.is_some()
    }

    pub(crate) fn preserved(&self) -> &[PathBuf] {
        &self.preserved
    }

    pub(crate) fn dismiss_archives(&mut self) {
        self.preserved.clear();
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
        self.review = None;
        self.blocked = false;
        self.error = None;
    }

    pub(crate) fn retry(&mut self) {
        if !self.blocked {
            self.error = None;
        }
    }

    pub(crate) fn save(&mut self, wake: &Wake) {
        if self.busy() || self.blocked || self.error.is_some() {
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
        if !self.shared || self.busy() {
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
        let value = merge_values(&given, current, &merged).unwrap_or(merged);
        self.capture(&value);
        Some(value)
    }

    pub(crate) fn save_confirmed(&mut self, value: &T) -> Result<(), String> {
        self.capture(value);
        let result = if let Some(error) = &self.error {
            Err(error.clone())
        } else if self.blocked {
            Err("Review the retained configuration inputs before saving.".into())
        } else if self.busy() {
            Err("Wait for the configuration task to finish before confirming this write.".into())
        } else if let Some(store) = &mut self.store {
            store.save().map_err(|error| error.to_string())
        } else {
            Err("The configuration store is unavailable; live changes were retained.".into())
        };
        if let Err(error) = &result {
            self.fail(error.clone());
        }
        result
    }

    pub(crate) fn prepare_recovery(&mut self, value: &T, wake: &Wake) {
        if self.busy() {
            return;
        }
        self.review = None;
        let Some(path) = self.path.clone() else {
            self.fail("There is no configuration folder to recover. Restore the configuration location and restart; live changes are retained in this window.".into());
            return;
        };
        let value = value.clone();
        let limit = self.limit;
        self.start(wake, move || {
            Finished::Reviewed(
                JsonStore::review_unloaded(&path, limit, value).map_err(|error| error.to_string()),
            )
        });
    }

    pub(crate) fn preserve_current(&mut self, value: &T, wake: &Wake) {
        if self.busy() {
            return;
        }
        let Some((mut store, snapshot)) = self.review.take() else {
            self.fail("Review the current files before replacing the configuration.".into());
            return;
        };
        if snapshot.live != *value {
            self.fail(
                "The live configuration changed after review. Review again; nothing was replaced."
                    .into(),
            );
            return;
        }
        let selected = value.clone();
        self.start(wake, move || {
            let result = store
                .resolve_snapshot(snapshot, selected)
                .map_err(|error| error.to_string());
            Finished::Resolved(store, result)
        });
    }

    pub(crate) fn cancel_review(&mut self) {
        self.review = None;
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
                            merge_values(started, pending, &merged).unwrap_or(merged)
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
            Ok(Finished::Reviewed(result)) => match result {
                Ok(review) => self.review = Some(review),
                Err(error) => errors.push(error),
            },
            Ok(Finished::Resolved(store, result)) => {
                self.store = Some(store);
                match result {
                    Ok(files) => {
                        self.blocked = false;
                        self.error = None;
                        self.preserved = files
                            .primary
                            .into_iter()
                            .chain([files.recovery, files.live])
                            .collect();
                    }
                    Err(error) => {
                        self.blocked = true;
                        errors.push(error);
                    }
                }
            }
            Err(error) => {
                self.blocked = true;
                errors.push(format!(
                    "{error}. Publication is unconfirmed; live state and existing files were kept. Review recovery before replacing anything."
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
