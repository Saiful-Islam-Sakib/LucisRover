use crate::{
    cloud::{Change, ChangeRecord, Inspection, Receipt},
    services::tasks::{self, CancelToken, Task, Wake},
};

use super::{CloudState, Update};

struct Pending {
    record: ChangeRecord,
    apply: bool,
    task: Task<Result<Option<Inspection>, String>>,
}

#[derive(Default)]
pub(super) struct Reconciliation {
    pending: Option<Pending>,
    message: Option<String>,
}

impl Reconciliation {
    pub(super) fn running(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn cancel(&self) {
        if let Some(pending) = &self.pending {
            pending.task.cancel();
        }
    }

    pub(super) fn cancel_read_only(&self) {
        if let Some(pending) = &self.pending
            && !pending.apply
        {
            pending.task.cancel();
        }
    }

    pub(super) fn clear_message(&mut self) {
        self.message = None;
    }
}

/// An unconfirmed request to add a connection that rclone has no remote for created nothing:
/// the app's own list only gains a connection once a request is confirmed, so clearing it loses
/// nothing. Any other unconfirmed outcome stays for the user to resolve.
fn created_nothing(record: &ChangeRecord, inspection: &Inspection) -> bool {
    matches!(record.receipt, None | Some(Receipt::Unconfirmed))
        && matches!(record.change, Change::Save { previous: None, .. })
        && inspection.remote_absent
}

impl CloudState {
    pub(crate) fn reconciliation_message(&self) -> Option<&str> {
        self.configuration.reconciliation.message.as_deref()
    }

    pub(crate) fn reconcile_known(&mut self, apply: bool, wake: &Wake) -> Result<(), String> {
        let record = self
            .pending_change()
            .cloned()
            .ok_or("There is no pending cloud request to inspect.")?;
        let service = self.svc.clone();
        self.start_reconciliation_using(apply, wake, move |cancel| {
            if apply && record.receipt == Some(Receipt::Unchanged) {
                Ok(Some(Inspection::default()))
            } else {
                service.inspect_change(&record.change, cancel.flag())
            }
        })
    }

    pub(super) fn start_reconciliation_using(
        &mut self,
        apply: bool,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Option<Inspection>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.configuration_admission()?;
        let record = self
            .pending_change()
            .cloned()
            .ok_or("There is no pending cloud request to inspect.")?;
        if apply {
            if matches!(record.receipt, None | Some(Receipt::Unconfirmed)) {
                return Err("Public settings cannot prove an unknown password or signed-in account. The unresolved request was kept; no outcome was inferred.".into());
            }
            if self.recovery_path().is_some() {
                return Err("Resolve the conflicting recovery snapshots before applying a receipt. Both files were kept.".into());
            }
        }
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let task = tasks::spawn("cloud-configuration-check", wake, cancel, move || {
            if worker_cancel.is_cancelled() {
                Ok(None)
            } else {
                work(&worker_cancel)
            }
        })
        .map_err(|error| error.to_string())?;
        self.configuration.reconciliation.pending = Some(Pending {
            record,
            apply,
            task,
        });
        self.configuration.reconciliation.message = None;
        self.configuration.progress = "Checking saved backend settings...".into();
        self.configuration.error = None;
        Ok(())
    }

    pub(super) fn poll_reconciliation(&mut self) -> Option<Update> {
        let owner = &mut self.configuration.reconciliation;
        let outcome = owner.pending.as_mut()?.task.try_outcome()?;
        let pending = owner.pending.take()?;
        let mut errors = Vec::new();
        let inspection = match outcome.result {
            Ok(Ok(inspection)) => inspection,
            Ok(Err(error)) => {
                errors.push(error);
                None
            }
            Err(error) => {
                errors.push(error.to_string());
                None
            }
        };
        errors.extend(outcome.exit_error.map(|error| error.to_string()));
        if self.pending_change() != Some(&pending.record) {
            errors.push(
                "The retained cloud request changed while being checked. No metadata was applied."
                    .into(),
            );
        }
        let mut notice = None;
        if errors.is_empty() {
            match inspection {
                None => notice = Some(
                    "Cloud verification was cancelled; its request and receipt remain unresolved."
                        .into(),
                ),
                Some(inspection)
                    if !pending.apply && created_nothing(&pending.record, &inspection) =>
                {
                    let result = self
                        .metadata
                        .as_mut()
                        .ok_or_else(|| {
                            "Cloud metadata is unavailable; the unfinished request was kept."
                                .to_owned()
                        })
                        .and_then(|metadata| {
                            let result = metadata
                                .record_receipt(Receipt::Unchanged)
                                .and_then(|()| metadata.finish_change(false))
                                .map_err(|error| error.to_string());
                            self.conns = metadata.connections().to_vec();
                            result
                        });
                    self.persistence_error = result.as_ref().err().cloned();
                    match result {
                        Ok(()) => notice = Some("The unfinished request to add a cloud connection created nothing in rclone, so it was cleared. Add the connection again when ready.".into()),
                        Err(error) => errors.push(format!("The unfinished request created nothing, but clearing it could not be saved: {error}")),
                    }
                }
                Some(inspection) if !pending.apply => {
                    notice = Some(format!(
                        "Backend check: requested public settings {}; previous public settings {}; remote {}. Passwords and the signed-in account were not verified. The retained receipt was not changed.",
                        if inspection.saved_fields_match {
                            "match"
                        } else {
                            "do not match"
                        },
                        if inspection.previous_fields_match {
                            "match"
                        } else {
                            "do not match"
                        },
                        if inspection.remote_absent {
                            "is absent"
                        } else {
                            "exists"
                        },
                    ));
                }
                Some(inspection) => {
                    if pending
                        .record
                        .receipt
                        .is_some_and(|receipt| inspection.confirms(receipt))
                    {
                        let result = self
                            .metadata
                            .as_mut()
                            .ok_or_else(|| {
                                "Cloud metadata is unavailable; the known receipt was kept."
                                    .to_owned()
                            })
                            .and_then(|metadata| {
                                let result = metadata
                                    .finish_change(true)
                                    .map_err(|error| error.to_string());
                                self.conns = metadata.connections().to_vec();
                                result
                            });
                        self.persistence_error = result.as_ref().err().cloned();
                        match result {
                            Ok(()) => notice = Some("The known cloud outcome was applied offline. Automatic connections are off; connect explicitly when ready. Passwords/accounts were not reverified and no backend write was replayed.".into()),
                            Err(error) => errors.push(format!("The known outcome is retained, but its offline metadata could not be saved: {error}")),
                        }
                    } else {
                        errors.push("Fresh backend readback disagrees with the known receipt. The request and receipt were kept; no metadata or backend change was applied.".into());
                    }
                }
            }
        }
        self.configuration.progress.clear();
        self.configuration.error = (!errors.is_empty()).then(|| errors.join("\n"));
        self.configuration.reconciliation.message = notice.clone();
        self.resume_cloud_connections_if_ready();
        let pause_close =
            self.configuration.error.is_some() && (pending.apply || self.persistence_pending());
        Some(Update {
            completed: None,
            error: self.configuration.error.clone(),
            notice,
            pause_close,
        })
    }
}
