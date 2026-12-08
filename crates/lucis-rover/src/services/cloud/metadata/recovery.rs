use super::*;
use crate::services::stores::json::{RecoverySnapshot, ResolutionFiles};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SnapshotChoice {
    Current,
    Saved,
    Recovery,
}

pub struct RecoveryReview {
    pub current_count: usize,
    pub saved: Result<Option<usize>, String>,
    pub recovered: Result<Option<usize>, String>,
    pub origin: Option<PathBuf>,
    pub pending: Vec<ChangeRecord>,
    snapshot: RecoverySnapshot<Document>,
}

pub(crate) struct ResolutionWork {
    metadata: Metadata,
    review: RecoveryReview,
    choice: SnapshotChoice,
    unlink: bool,
}

pub(crate) struct SnapshotResolution {
    pub(crate) metadata: Metadata,
    pub(crate) files: ResolutionFiles,
}

impl ResolutionWork {
    pub(crate) fn execute(mut self) -> Result<SnapshotResolution, String> {
        let files = self
            .metadata
            .resolve_recovery(self.review, self.choice, self.unlink)
            .map_err(|error| format!("Couldn't reconcile cloud settings: {error}"))?;
        Ok(SnapshotResolution {
            metadata: self.metadata,
            files,
        })
    }
}

impl RecoveryReview {
    fn selected(&self, choice: SnapshotChoice) -> io::Result<&Document> {
        match choice {
            SnapshotChoice::Current => Ok(&self.snapshot.live),
            SnapshotChoice::Saved => self
                .snapshot
                .saved
                .as_ref()
                .map_err(|error| io::Error::other(error.clone()))?
                .as_ref()
                .ok_or_else(|| io::Error::other("The saved snapshot is missing.")),
            SnapshotChoice::Recovery => self
                .snapshot
                .recovered
                .as_ref()
                .map_err(|error| io::Error::other(error.clone()))?
                .as_ref()
                .ok_or_else(|| io::Error::other("The recovery snapshot is missing.")),
        }
    }

    pub fn selected_connections(&self, choice: SnapshotChoice) -> io::Result<&[Conn]> {
        let selected = self.selected(choice)?;
        validate(selected).map_err(io::Error::other)?;
        Ok(&selected.conns)
    }

    pub fn requires_unlink(&self, choice: SnapshotChoice) -> bool {
        let selected = self.selected(choice).ok();
        self.pending.iter().any(|pending| {
            !selected
                .and_then(|document| document.change.as_ref())
                .is_some_and(|selected| selected.covers(pending))
        })
    }
}

impl Metadata {
    pub(crate) fn prepare_resolution(
        &self,
        review: RecoveryReview,
        choice: SnapshotChoice,
        unlink: bool,
    ) -> ResolutionWork {
        ResolutionWork {
            metadata: self.clone(),
            review,
            choice,
            unlink,
        }
    }

    pub fn recovery_review(&self) -> io::Result<RecoveryReview> {
        let document = self
            .recovery
            .as_ref()
            .map_or_else(|| self.store.value(), |(_, document)| document)
            .clone();
        validate(&document).map_err(io::Error::other)?;
        let snapshot = self.store.recovery_snapshot(document)?;
        let summary = |document: &Result<Option<Document>, String>| {
            document
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|document| {
                    document
                        .as_ref()
                        .map(|document| validate(document).map(|()| document.conns.len()))
                        .transpose()
                })
        };
        let mut pending = Vec::new();
        for document in std::iter::once(&snapshot.live)
            .chain(snapshot.saved.as_ref().ok().and_then(Option::as_ref))
            .chain(snapshot.recovered.as_ref().ok().and_then(Option::as_ref))
        {
            if validate(document).is_ok()
                && let Some(record) = document.change.as_ref().filter(|record| !record.settled)
                && !pending.contains(record)
            {
                pending.push(record.clone());
            }
        }
        Ok(RecoveryReview {
            current_count: snapshot.live.conns.len(),
            saved: summary(&snapshot.saved),
            recovered: summary(&snapshot.recovered),
            origin: snapshot.origin.clone(),
            pending,
            snapshot,
        })
    }

    pub(crate) fn resolve_recovery(
        &mut self,
        review: RecoveryReview,
        choice: SnapshotChoice,
        unlink: bool,
    ) -> io::Result<ResolutionFiles> {
        let selected = review.selected(choice)?;
        validate(selected).map_err(io::Error::other)?;
        if !unlink && review.requires_unlink(choice) {
            return Err(io::Error::other(
                "Choosing this snapshot requires explicitly removing unresolved shortcuts. Their backend outcomes cannot be inferred; all intents will remain archived.",
            ));
        }
        let mut selected = selected.clone();
        if unlink {
            let mut record = selected
                .change
                .iter()
                .filter(|record| {
                    review.pending.iter().any(|pending| {
                        pending.change.connection().id == record.change.connection().id
                    })
                })
                .chain(review.pending.iter())
                .find(|record| {
                    matches!(
                        record.receipt,
                        Some(Receipt::Saved | Receipt::Deleted | Receipt::Unchanged)
                    )
                })
                .or_else(|| review.pending.first())
                .cloned()
                .ok_or_else(|| io::Error::other("There is no unresolved shortcut to unlink."))?;
            selected.conns.retain(|connection| {
                !review
                    .pending
                    .iter()
                    .any(|record| record.change.connection().id == connection.id)
            });
            record.settled = true;
            record.resolution = Some(Resolution::Unlinked);
            selected.change = Some(record);
            selected.version = selected.version.max(RECONCILIATION_VERSION);
        }
        // An unsettled intent must still match its original row exactly; its gate pauses startup.
        if !selected
            .change
            .as_ref()
            .is_some_and(|record| !record.settled)
        {
            for connection in &mut selected.conns {
                connection.automount = false;
            }
        }
        validate(&selected).map_err(io::Error::other)?;
        let files = self.store.resolve_snapshot(review.snapshot, selected)?;
        self.recovery = None;
        self.warning = None;
        Ok(files)
    }
}
