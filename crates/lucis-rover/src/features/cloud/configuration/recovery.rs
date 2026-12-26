use crate::{
    cloud::{self, Metadata},
    services::stores::json::ResolutionFiles,
    services::tasks::{self, CancelToken, Task, Wake},
};

use super::{CloudState, Update};
use crate::features::cloud::state::RecoveryDialog;

pub(super) enum Outcome {
    Review(Box<cloud::RecoveryReview>),
    Resolved(Box<cloud::SnapshotResolution>),
}

struct Pending {
    task: Task<Result<Option<Outcome>, String>>,
    cancel: CancelToken,
    revision: u64,
    apply: bool,
}

#[derive(Default)]
pub(super) struct Recovery {
    pending: Option<Pending>,
    unresolved: bool,
    archived: Option<ResolutionFiles>,
}

impl Recovery {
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
}

impl CloudState {
    pub(crate) fn snapshot_recovery_running(&self) -> bool {
        self.configuration.recovery.running()
    }

    pub(crate) fn snapshot_recovery_applying(&self) -> bool {
        self.configuration
            .recovery
            .pending
            .as_ref()
            .is_some_and(|pending| pending.apply)
    }

    pub(crate) fn snapshot_recovery_unresolved(&self) -> bool {
        self.configuration.recovery.unresolved
    }

    pub(crate) fn snapshot_archives(&self) -> Option<&ResolutionFiles> {
        self.configuration.recovery.archived.as_ref()
    }

    pub(crate) fn review_recovery(&mut self, wake: &Wake) -> Result<(), String> {
        let metadata = self
            .metadata
            .as_ref()
            .ok_or("Cloud metadata is unavailable; restore a readable snapshot and Retry.")?
            .clone();
        self.start_recovery_using(false, wake, move |cancel| {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            let review = metadata
                .recovery_review()
                .map_err(|error| format!("Couldn't review retained cloud settings: {error}"))?;
            Ok((!cancel.is_cancelled()).then(|| Outcome::Review(Box::new(review))))
        })
    }

    pub(crate) fn resolve_recovery(&mut self, wake: &Wake) -> Result<(), String> {
        let dialog = self
            .recovery_dialog
            .take()
            .ok_or("There is no reviewed cloud recovery to apply.")?;
        let work: cloud::ResolutionWork = self
            .metadata
            .as_ref()
            .ok_or("Cloud metadata is unavailable; retained snapshots were not replaced.")?
            .prepare_resolution(dialog.review, dialog.choice, dialog.unlink);
        let service = self.svc.clone();
        self.start_recovery_using(true, wake, move |cancel| {
            if cancel.is_cancelled() {
                return Ok(None);
            }
            let _lease = service.configuration_lease()?;
            if cancel.is_cancelled() {
                return Ok(None);
            }
            // Once publication starts, complete it; the original live model stays UI-owned.
            work.execute()
                .map(|resolved| Some(Outcome::Resolved(Box::new(resolved))))
        })
    }

    pub(super) fn start_recovery_using(
        &mut self,
        apply: bool,
        wake: &Wake,
        work: impl FnOnce(&CancelToken) -> Result<Option<Outcome>, String> + Send + 'static,
    ) -> Result<(), String> {
        self.configuration_admission()?;
        let revision = self
            .metadata
            .as_ref()
            .ok_or("Cloud metadata is unavailable.")?
            .revision();
        if apply {
            self.svc.pause_configuration()?;
        }
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let task = match tasks::spawn("cloud-snapshot-recovery", wake, cancel.clone(), move || {
            work(&worker_cancel)
        }) {
            Ok(task) => task,
            Err(error) => {
                self.resume_cloud_connections_if_ready();
                return Err(format!("{error}. No recovery file operation was started."));
            }
        };
        self.configuration.recovery.pending = Some(Pending {
            task,
            cancel,
            revision,
            apply,
        });
        self.clear_recovery_errors();
        self.configuration.progress = if apply {
            "Reconciling retained cloud snapshots..."
        } else {
            "Reading retained cloud snapshots..."
        }
        .into();
        Ok(())
    }

    pub(super) fn poll_snapshot_recovery(&mut self) -> Option<Update> {
        let outcome = self
            .configuration
            .recovery
            .pending
            .as_mut()?
            .task
            .try_outcome()?;
        let pending = self.configuration.recovery.pending.take()?;
        let mut errors = Vec::new();
        let mut notice = None;
        let mut applied = false;
        let value = match outcome.result {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                errors.push(error);
                None
            }
            Err(error) => {
                errors.push(format!("{error}. Recovery completion is unconfirmed; original accepted settings remain in memory. Review retained files instead of replaying backend work."));
                None
            }
        };
        errors.extend(outcome.exit_error.map(|error| error.to_string()));
        if self.metadata.as_ref().map(Metadata::revision) != Some(pending.revision) {
            errors.push("Live cloud metadata changed during recovery. No newer in-memory state was replaced; review the retained files before retrying.".into());
        } else {
            match value {
                Some(Outcome::Review(review)) if !pending.apply => {
                    if !self.configuration.closing && !pending.cancel.is_cancelled() {
                        self.recovery_dialog = Some(RecoveryDialog {
                            review: *review,
                            choice: cloud::SnapshotChoice::Current,
                            unlink: false,
                        });
                    } else {
                        notice = Some("Cancelled. The cloud settings weren't changed.".into());
                    }
                }
                Some(Outcome::Resolved(resolved)) if pending.apply => {
                    let cloud::SnapshotResolution { metadata, files } = *resolved;
                    self.conns = metadata.connections().to_vec();
                    self.metadata = Some(metadata);
                    self.persistence_error = None;
                    self.configuration.recovery.unresolved = false;
                    self.seen.clear();
                    self.open_when_ready = None;
                    let message = if self.pending_change().is_some() {
                        "Copies were kept, but the unfinished change is still there, so cloud drives won't connect automatically yet."
                    } else {
                        "Cloud settings sorted out; copies of every version were kept. Cloud drives stay disconnected until you connect them."
                    };
                    let folder = files.live.parent().unwrap_or(&files.live).display();
                    notice = Some(format!("{message}\nCopies are in {folder}"));
                    self.configuration.recovery.archived = Some(files);
                    applied = true;
                }
                Some(_) => errors.push("The cloud recovery worker returned the wrong response kind. Original live settings were kept; review retained files.".into()),
                None if errors.is_empty() => notice = Some(
                    "Cloud recovery was cancelled before file publication; accepted settings were kept.".into()
                ),
                None => {}
            }
        }
        if pending.apply && !applied && !errors.is_empty() {
            self.configuration.recovery.unresolved = true;
            self.persistence_error = Some(errors.join("\n"));
        }
        self.configuration.progress.clear();
        self.configuration.error = (!errors.is_empty()).then(|| errors.join("\n"));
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
