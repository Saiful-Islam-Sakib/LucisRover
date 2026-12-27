use std::{
    collections::BTreeMap,
    sync::mpsc::{self, Receiver, SyncSender},
};

use crate::{
    cloud::{Change, Receipt},
    services::tasks::{self, CancelToken, Task, TaskError, Wake},
};

use super::state::CloudState;

mod reconciliation;
mod recovery;

pub(super) enum Event {
    Progress(String),
    Receipt(Receipt),
}

struct Pending {
    change: Change,
    task: Task<Result<(), String>>,
    events: Receiver<Event>,
    receipt: Option<Receipt>,
    errors: Vec<String>,
}

#[derive(Default)]
pub(super) struct Configuration {
    pending: Option<Pending>,
    closing: bool,
    progress: String,
    error: Option<String>,
    reconciliation: reconciliation::Reconciliation,
    recovery: recovery::Recovery,
}

pub(super) struct Update {
    pub completed: Option<Change>,
    pub error: Option<String>,
    pub notice: Option<String>,
    pub pause_close: bool,
}

impl CloudState {
    pub(crate) fn configuration_running(&self) -> bool {
        self.configuration.pending.is_some()
            || self.configuration.reconciliation.running()
            || self.snapshot_recovery_running()
            || self.recovery_dialog.is_some()
    }

    pub(crate) fn block_configuration(&mut self) {
        self.configuration.closing = true;
        self.discovery.begin_shutdown();
        self.mounts.block_new();
        self.recovery_dialog = None;
        self.configuration.reconciliation.cancel_read_only();
        self.configuration.recovery.cancel_read_only();
        if let Err(error) = self.svc.cancel_startup() {
            self.configuration.error = Some(error);
        }
    }

    pub(crate) fn resume_configuration(&mut self) {
        self.configuration.closing = false;
        self.discovery.keep_running();
        // Drives left running for the next launch are taken back.
        for id in self.mounts.keep_running() {
            if let Some(conn) = self.get(&id).cloned()
                && let Err(error) = self.connect(conn, None)
            {
                self.configuration.error = Some(error);
            }
        }
        self.resume_cloud_connections_if_ready();
    }

    pub(crate) fn resume_cloud_connections_if_ready(&mut self) {
        if self.connections_enabled
            && self.metadata_ready().is_ok()
            && let Err(error) = self.svc.resume_connections()
        {
            self.configuration.error = Some(error);
        }
    }

    pub(super) fn configuration_progress(&self) -> Option<&str> {
        (self.configuration.pending.is_some()
            || self.configuration.reconciliation.running()
            || self.snapshot_recovery_running())
        .then_some(&self.configuration.progress)
    }

    pub(super) fn configuration_error(&self) -> Option<&str> {
        self.configuration.error.as_deref()
    }

    pub(super) fn cancel_configuration(&self) {
        if let Some(pending) = &self.configuration.pending {
            pending.task.cancel();
        }
        self.configuration.reconciliation.cancel();
        self.configuration.recovery.cancel();
    }

    pub(super) fn configuration_admission(&self) -> Result<(), String> {
        if self.configuration.closing {
            return Err("Choose Keep running before changing cloud connections.".into());
        }
        if self.recovery_dialog.is_some() {
            return Err("Close the cloud recovery review before starting another request.".into());
        }
        if self.configuration_running() {
            return Err(
                "Wait for the accepted cloud request to finish before starting another.".into(),
            );
        }
        Ok(())
    }

    pub(super) fn clear_recovery_errors(&mut self) {
        self.configuration.error = None;
        self.configuration.reconciliation.clear_message();
    }

    pub(super) fn start_configuration(
        &mut self,
        change: Change,
        secrets: BTreeMap<String, String>,
        sign_in: bool,
        wake: &Wake,
    ) -> Result<(), String> {
        let worker_change = change.clone();
        let service = self.svc.clone();
        let wake = wake.clone();
        self.start_configuration_using(change, move |events, cancel| {
            let worker_cancel = cancel.clone();
            tasks::spawn("cloud-configuration", &wake, cancel, move || {
                let progress = |message: &str| {
                    if let Err(error) = events.send(Event::Progress(message.to_owned())) {
                        eprintln!("Cloud progress delivery failed: {error}");
                    }
                };
                let receipt = |receipt| {
                    events.send(Event::Receipt(receipt)).map_err(|_| {
                        "The cloud receipt owner closed; completion is unconfirmed.".to_owned()
                    })
                };
                service.perform_change(
                    &worker_change,
                    &secrets,
                    sign_in,
                    worker_cancel.flag(),
                    &progress,
                    &receipt,
                )
            })
        })
    }

    fn start_configuration_using(
        &mut self,
        change: Change,
        spawn: impl FnOnce(
            SyncSender<Event>,
            CancelToken,
        ) -> Result<Task<Result<(), String>>, TaskError>,
    ) -> Result<(), String> {
        self.configuration_admission()?;
        self.metadata_ready()?;
        self.svc.pause_configuration()?;
        let accepted = self
            .metadata
            .as_mut()
            .ok_or("Cloud metadata is unavailable.")?
            .begin_change(change.clone(), &self.conns);
        if let Err(error) = accepted {
            let message = format!(
                "The cloud request could not be durably recorded; no backend command was started: {error}"
            );
            self.settle_unstarted(&message);
            return Err(message);
        }
        // A request produces at most four progress messages and one receipt.
        let (sender, events) = mpsc::sync_channel(8);
        let task = match spawn(sender, CancelToken::default()) {
            Ok(task) => task,
            Err(error) => {
                let message = format!("{error}. No cloud backend command was started.");
                self.settle_unstarted(&message);
                return Err(message);
            }
        };
        self.configuration.pending = Some(Pending {
            change,
            task,
            events,
            receipt: None,
            errors: Vec::new(),
        });
        self.configuration.progress = "Preparing cloud configuration...".into();
        self.configuration.error = None;
        self.configuration.reconciliation.clear_message();
        Ok(())
    }

    fn settle_unstarted(&mut self, message: &str) {
        let result = self
            .metadata
            .as_mut()
            .ok_or_else(|| {
                "Cloud metadata is unavailable; the unstarted request could not be acknowledged."
                    .to_owned()
            })
            .and_then(|metadata| {
                if metadata.pending_change().is_some() {
                    metadata
                        .record_receipt(Receipt::Unchanged)
                        .and_then(|()| metadata.finish_change(false))
                        .map_err(|error| error.to_string())
                } else {
                    Ok(())
                }
            });
        self.persistence_error = result.err();
        self.configuration.error = Some(match &self.persistence_error {
            Some(error) => {
                format!("{message}\nThe unstarted intent also needs a metadata-only save: {error}")
            }
            None => message.to_owned(),
        });
        self.resume_cloud_connections_if_ready();
    }

    fn configuration_events(&mut self) {
        let events: Vec<_> = match &self.configuration.pending {
            Some(pending) => pending.events.try_iter().collect(),
            None => return,
        };
        for event in events {
            match event {
                Event::Progress(progress) => self.configuration.progress = progress,
                Event::Receipt(receipt) => {
                    let Some(pending) = &mut self.configuration.pending else {
                        return;
                    };
                    if pending.receipt.is_some_and(|known| known != receipt) {
                        pending.errors.push("The cloud worker returned contradictory receipts; its request will not be replayed.".into());
                        continue;
                    }
                    pending.receipt = Some(receipt);
                    let result = self
                        .metadata
                        .as_mut()
                        .ok_or_else(|| {
                            "Cloud metadata is unavailable; the receipt could not be saved."
                                .to_owned()
                        })
                        .and_then(|metadata| {
                            metadata
                                .record_receipt(receipt)
                                .map_err(|error| error.to_string())
                        });
                    if let Err(error) = result {
                        self.persistence_error = Some(error.clone());
                        pending.errors.push(format!("The cloud receipt was retained in memory but could not be saved: {error}"));
                    }
                }
            }
        }
    }

    pub(super) fn poll_configuration(&mut self) -> Option<Update> {
        if let Some(update) = self.poll_snapshot_recovery() {
            return Some(update);
        }
        if let Some(update) = self.poll_reconciliation() {
            return Some(update);
        }
        self.configuration_events();
        let outcome = self.configuration.pending.as_mut()?.task.try_outcome()?;
        self.configuration_events();
        let mut pending = self.configuration.pending.take()?;
        let successful = match outcome.result {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                pending.errors.push(error);
                false
            }
            Err(error) => {
                pending.errors.push(format!(
                    "{error}. Cloud configuration completion is unconfirmed; the original request will not be replayed."
                ));
                false
            }
        };
        pending
            .errors
            .extend(outcome.exit_error.map(|error| error.to_string()));
        if pending.receipt.is_none() {
            let result = self
                .metadata
                .as_mut()
                .ok_or_else(|| {
                    "Cloud metadata is unavailable; the unknown outcome could not be recorded."
                        .to_owned()
                })
                .and_then(|metadata| {
                    metadata
                        .record_receipt(Receipt::Unconfirmed)
                        .map_err(|error| error.to_string())
                });
            if let Err(error) = result {
                self.persistence_error = Some(error.clone());
                pending.errors.push(error);
            }
            if successful {
                pending.errors.push(
                    "The cloud worker returned without an acknowledged configuration change."
                        .into(),
                );
            }
        }
        let expected = matches!(
            (&pending.change, pending.receipt),
            (Change::Save { .. }, Some(Receipt::Saved))
                | (Change::Remove { .. }, Some(Receipt::Deleted))
        );
        if successful && !expected && pending.errors.is_empty() {
            pending
                .errors
                .push("The cloud worker did not confirm the requested change.".into());
        }
        let can_settle = pending.receipt == Some(Receipt::Unchanged)
            || successful && expected && pending.errors.is_empty();
        let mut completed = None;
        if can_settle && self.persistence_error.is_none() {
            let result = self
                .metadata
                .as_mut()
                .ok_or_else(|| {
                    "Cloud metadata is unavailable; completion could not be saved.".to_owned()
                })
                .and_then(|metadata| {
                    let result = metadata
                        .finish_change(false)
                        .map_err(|error| error.to_string());
                    self.conns = metadata.connections().to_vec();
                    result
                });
            match result {
                Ok(()) if successful && expected => completed = Some(pending.change),
                Ok(()) => {}
                Err(error) => {
                    self.persistence_error = Some(error.clone());
                    pending.errors.push(format!("Backend completion was retained, but cloud metadata could not be saved: {error}"));
                }
            }
        }
        self.configuration.progress.clear();
        let error = pending.errors.join("\n");
        // Advice says what to do next, so it's only added when the change is known to have left
        // nothing behind; a saved or unresolved change keeps its own words first.
        self.configuration.error = (!pending.errors.is_empty()).then(|| {
            if pending.receipt == Some(Receipt::Unchanged) {
                super::advice::explain_change(&error)
            } else {
                error
            }
        });
        self.resume_cloud_connections_if_ready();
        Some(Update {
            completed,
            error: self.configuration.error.clone(),
            notice: None,
            pause_close: self.configuration.error.is_some(),
        })
    }
}

#[cfg(test)]
mod tests;
