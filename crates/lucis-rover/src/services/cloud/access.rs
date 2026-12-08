use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Default)]
struct Inner {
    mounts: HashMap<String, Option<char>>,
    startup: Option<Arc<AtomicBool>>,
    connections: Arc<AtomicBool>,
}

/// Shared admission only; task results and process handles belong to the runtime owner.
#[derive(Clone, Default)]
pub struct Cloud {
    inner: Arc<Mutex<Inner>>,
}

const OWNERSHIP_ERROR: &str = "Cloud drive ownership is unavailable after an earlier task failure. No new cloud work was started.";

impl Cloud {
    pub fn configuration_lease(
        &self,
    ) -> Result<lucis_rover_platform::credentials::StoreLock, String> {
        let writer = lucis_rover_platform::credentials::StoreLock::acquire(Duration::from_secs(30))
            .map_err(|error| format!("Couldn't serialize cloud configuration changes: {error}"))?;
        let inner = self.inner.lock().map_err(|_| OWNERSHIP_ERROR)?;
        if !inner.mounts.is_empty() {
            return Err("A cloud connection still owns preparation or a process. Disconnect it and wait for actual exit before changing configuration; no configuration command was started.".into());
        }
        Ok(writer)
    }

    pub fn begin_startup(&self) -> Result<Arc<AtomicBool>, String> {
        let cancelled = Arc::new(AtomicBool::new(false));
        if let Some(previous) = self
            .inner
            .lock()
            .map_err(|_| OWNERSHIP_ERROR)?
            .startup
            .replace(cancelled.clone())
        {
            previous.store(true, Ordering::Release);
        }
        Ok(cancelled)
    }

    pub fn cancel_startup(&self) -> Result<(), String> {
        if let Some(cancelled) = &self.inner.lock().map_err(|_| OWNERSHIP_ERROR)?.startup {
            cancelled.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub fn pause_configuration(&self) -> Result<(), String> {
        let inner = self.inner.lock().map_err(|_| OWNERSHIP_ERROR)?;
        if !inner.mounts.is_empty() {
            return Err("Disconnect cloud drives and wait for their preparation/processes before changing saved connections. Active uploads will not be stopped automatically.".into());
        }
        inner.connections.store(true, Ordering::Release);
        if let Some(startup) = &inner.startup {
            startup.store(true, Ordering::Release);
        }
        Ok(())
    }

    pub fn resume_connections(&self) -> Result<(), String> {
        let mut inner = self.inner.lock().map_err(|_| OWNERSHIP_ERROR)?;
        if inner.connections.load(Ordering::Acquire) {
            inner.connections = Arc::new(AtomicBool::new(false));
        }
        Ok(())
    }

    pub(super) fn acquire_mount(
        &self,
        id: &str,
        startup: Option<Arc<AtomicBool>>,
    ) -> Result<MountPermit, String> {
        let mut inner = self.inner.lock().map_err(|_| OWNERSHIP_ERROR)?;
        if inner.connections.load(Ordering::Acquire)
            || startup
                .as_ref()
                .is_some_and(|cancel| cancel.load(Ordering::Acquire))
        {
            return Err("Cloud connections are paused; the connection was not started.".into());
        }
        if inner.mounts.contains_key(id) {
            return Err(
                "This cloud connection still owns work. Wait for actual exit before reconnecting."
                    .into(),
            );
        }
        let epoch = inner.connections.clone();
        inner.mounts.insert(id.to_owned(), None);
        Ok(MountPermit(Arc::new(Registration {
            service: self.clone(),
            id: id.to_owned(),
            epoch,
            startup,
        })))
    }
}

#[derive(Clone)]
pub(super) struct MountPermit(Arc<Registration>);

struct Registration {
    service: Cloud,
    id: String,
    epoch: Arc<AtomicBool>,
    startup: Option<Arc<AtomicBool>>,
}

impl MountPermit {
    pub(super) fn cancelled(&self) -> bool {
        self.0.epoch.load(Ordering::Acquire)
            || self
                .0
                .startup
                .as_ref()
                .is_some_and(|cancel| cancel.load(Ordering::Acquire))
    }

    pub(super) fn reserve_letter(&self, candidates: &[char]) -> Result<char, String> {
        let mut inner = self.0.service.inner.lock().map_err(|_| OWNERSHIP_ERROR)?;
        let letter = candidates
            .iter()
            .copied()
            .find(|candidate| {
                candidate.is_ascii_uppercase()
                    && !inner
                        .mounts
                        .values()
                        .any(|letter| *letter == Some(*candidate))
            })
            .ok_or("No requested drive letter is free of other owned connection requests.")?;
        *inner.mounts.get_mut(&self.0.id).ok_or(OWNERSHIP_ERROR)? = Some(letter);
        Ok(letter)
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        match self.service.inner.lock() {
            Ok(mut inner) => {
                inner.mounts.remove(&self.id);
            }
            Err(_) => eprintln!(
                "Cloud admission cleanup failed after a poisoned ownership lock; configuration changes remain blocked."
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reservations_last_until_every_owner_exits_and_cannot_choose_the_same_letter() {
        let service = Cloud::default();
        let first = service.acquire_mount("first", None).unwrap();
        assert_eq!(first.reserve_letter(&['Z', 'Y']).unwrap(), 'Z');
        let retained = first.clone();
        drop(first);
        let second = service.acquire_mount("second", None).unwrap();
        assert_eq!(second.reserve_letter(&['Z', 'Y']).unwrap(), 'Y');
        drop(retained);
        let third = service.acquire_mount("third", None).unwrap();
        assert_eq!(third.reserve_letter(&['Z']).unwrap(), 'Z');
        drop((second, third));
        service.pause_configuration().unwrap();
    }

    #[test]
    fn poisoned_admission_is_an_explicit_error_not_an_unlocked_default() {
        let service = Cloud::default();
        let worker = service.clone();
        assert!(
            std::thread::spawn(move || {
                let _guard = worker.inner.lock().unwrap();
                panic!("injected cloud admission failure");
            })
            .join()
            .is_err()
        );
        assert!(
            service
                .pause_configuration()
                .unwrap_err()
                .contains("ownership")
        );
        assert!(service.begin_startup().unwrap_err().contains("ownership"));
        assert!(service.cancel_startup().unwrap_err().contains("ownership"));
        assert!(
            service
                .resume_connections()
                .unwrap_err()
                .contains("ownership")
        );
        assert!(service.acquire_mount("owned", None).is_err());
    }
}
