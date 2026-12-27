use super::state::Storage;
use crate::services::tasks::{CancelToken, LatestQuery, TaskError, Wake};
use lucis_rover_storage::Snapshot;

#[derive(Default)]
pub(super) struct Inventory {
    snapshot: LatestQuery<Option<Snapshot>>,
    distros: LatestQuery<Result<Vec<String>, String>>,
    error: Option<String>,
    closing: bool,
    refresh_on_resume: bool,
}

impl Storage {
    pub(crate) fn refresh_inventory(&mut self, wake: &Wake) -> Vec<String> {
        self.refresh_inventory_using(
            wake,
            |cancel| {
                let snapshot = crate::winstorage::snapshot_until(&|| cancel.is_cancelled())?;
                (!cancel.is_cancelled()).then_some(snapshot)
            },
            |cancel| crate::wsl::distributions(cancel.flag()),
        )
    }

    fn refresh_inventory_using(
        &mut self,
        wake: &Wake,
        snapshot: impl FnOnce(&CancelToken) -> Option<Snapshot> + Send + 'static,
        distros: impl FnOnce(&CancelToken) -> Result<Vec<String>, String> + Send + 'static,
    ) -> Vec<String> {
        if self.inventory.closing {
            return vec!["Storage refresh is unavailable while the application is closing.".into()];
        }
        let mut notices = Vec::new();
        if let Err(error) = self
            .inventory
            .snapshot
            .request("storage-inventory", wake, snapshot)
        {
            notices.push(self.inventory_failed(error));
        }
        if let Err(error) = self
            .inventory
            .distros
            .request("wsl-discovery", wake, distros)
        {
            let message = format!("Couldn't load WSL distributions: {error}");
            self.distributions_loaded(Err(message.clone()));
            notices.push(message);
        }
        notices
    }

    pub(crate) fn poll_inventory(&mut self) -> Vec<String> {
        let mut notices = Vec::new();
        let update = self.inventory.snapshot.poll_outcomes();
        if let Some(outcome) = update.retired {
            notices.extend(
                [outcome.result.err(), outcome.exit_error]
                    .into_iter()
                    .flatten()
                    .map(|error| format!("A retired storage inventory request failed: {error}")),
            );
        }
        if let Some(outcome) = update.current {
            match outcome.result {
                Ok(Some(snapshot)) => {
                    // Data returned before a late worker failure is current, but incomplete.
                    let problems: Vec<_> = snapshot
                        .diagnostics
                        .iter()
                        .map(ToString::to_string)
                        .chain(outcome.exit_error.map(|error| {
                            format!("The inventory worker failed after returning data: {error}")
                        }))
                        .collect();
                    let error = (!problems.is_empty()).then(|| {
                        format!(
                            "Storage inventory is incomplete:\n{}\nUse Rescan to retry.",
                            problems.join("\n")
                        )
                    });
                    self.snap = Some(snapshot);
                    self.recheck = self
                        .linux_mounts
                        .iter()
                        .filter(|record| !record.uncertain)
                        .cloned()
                        .collect();
                    if let Some(error) = &error {
                        notices.push(error.clone());
                    }
                    self.inventory.error = error;
                }
                result => {
                    let error = result.err().unwrap_or_else(|| TaskError::Incomplete {
                        name: "storage-inventory".into(),
                    });
                    notices.push(self.inventory_failed(error));
                    if let Some(error) = outcome.exit_error {
                        notices.push(format!(
                            "The storage inventory worker also failed while exiting: {error}"
                        ));
                    }
                }
            }
        }
        let update = self.inventory.distros.poll();
        if let Some(error) = update.retired_error {
            notices.push(format!("A retired WSL discovery request failed: {error}"));
        }
        if let Some(result) = update.value {
            match result {
                Ok(result) => self.distributions_loaded(result),
                Err(error) => {
                    let message = format!("Couldn't load WSL distributions: {error}");
                    self.distributions_loaded(Err(message.clone()));
                    notices.push(message);
                }
            }
        }
        notices
    }

    pub(crate) fn inventory_running(&self) -> bool {
        self.inventory_loading() || self.distributions_loading()
    }

    pub(super) fn inventory_loading(&self) -> bool {
        self.inventory.snapshot.is_busy()
    }

    pub(super) fn distributions_loading(&self) -> bool {
        self.inventory.distros.is_busy()
    }

    pub(super) fn inventory_error(&self) -> Option<&str> {
        self.inventory.error.as_deref()
    }

    pub(crate) fn close_inventory(&mut self) {
        self.inventory.refresh_on_resume |= self.inventory_running();
        self.inventory.closing = true;
        self.inventory.snapshot.cancel();
        self.inventory.distros.cancel();
    }

    pub(crate) fn resume_inventory(&mut self) -> bool {
        self.inventory.closing = false;
        std::mem::take(&mut self.inventory.refresh_on_resume)
    }

    pub(super) fn changed_inventory(&mut self) -> bool {
        if self.inventory.closing {
            self.inventory.refresh_on_resume = true;
            false
        } else {
            true
        }
    }

    fn inventory_failed(&mut self, error: TaskError) -> String {
        let message = format!(
            "Couldn't load storage inventory: {error}\nAny previous inventory may be out of date. Use Rescan to retry."
        );
        self.inventory.error = Some(message.clone());
        message
    }

    fn distributions_loaded(&mut self, result: Result<Vec<String>, String>) {
        match result {
            Ok(distros) => {
                if self
                    .selected_distro
                    .as_ref()
                    .is_none_or(|selected| !distros.contains(selected))
                {
                    self.selected_distro = distros.first().cloned();
                }
                self.wsl_error = None;
                self.wsl_distros = distros;
            }
            Err(error) => {
                self.wsl_error = Some(error);
                self.wsl_distros.clear();
                self.selected_distro = None;
            }
        }
    }
}

#[cfg(test)]
mod tests;
