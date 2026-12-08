use super::state::PluginState;
use crate::services::{
    plugins::{InstallFailure, InstallReport, SAMPLES, install_samples_in},
    tasks::{self, CancelToken, Task, TaskError, Wake},
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, SyncSender},
};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Samples,
    Folder { side: usize },
}

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Self::Samples => "sample plugin installation",
            Self::Folder { .. } => "plugins folder creation",
        }
    }
}

#[derive(Clone)]
pub(super) struct Request {
    pub(super) kind: Kind,
    pub(super) root: PathBuf,
}

impl Request {
    fn perform(self, receipt: SyncSender<InstallReport>) -> Completed {
        match self.kind {
            Kind::Samples => Completed::Samples(install_samples_in(&self.root, |report| {
                receipt.send(report.clone()).map_err(|_| {
                    "The sample receipt receiver stopped. Inspect the plugins folder before retrying.".into()
                })
            })),
            Kind::Folder { .. } => Completed::Folder(
                lucis_rover_ops::osfs::create_dir_all(&self.root)
                    .map_err(|error| format!("Couldn't create {}: {error}", self.root.display())),
            ),
        }
    }

    fn failure(&self, error: &str) -> String {
        format!("Plugin {} failed: {error}", self.kind.label())
    }
}

enum Completed {
    Samples(Result<InstallReport, InstallFailure>),
    Folder(Result<(), String>),
}

struct Pending {
    request: Request,
    task: Task<Completed>,
    receipts: Receiver<InstallReport>,
    report: InstallReport,
}

#[derive(Default)]
pub(super) struct Management {
    pending: Option<Pending>,
    error: Option<String>,
}

pub(super) struct Update {
    pub(super) root: PathBuf,
    pub(super) report: InstallReport,
    pub(super) folder: Option<(usize, PathBuf)>,
    pub(super) notices: Vec<String>,
    pub(super) failed: bool,
}

impl PluginState {
    pub(crate) fn management_running(&self) -> bool {
        self.management.pending.is_some()
    }

    pub(super) fn management_label(&self) -> Option<&'static str> {
        self.management
            .pending
            .as_ref()
            .map(|pending| pending.request.kind.label())
    }

    pub(crate) fn management_error(&self) -> Option<&str> {
        self.management.error.as_deref()
    }

    pub(super) fn start_management(&mut self, request: Request, wake: &Wake) -> Result<(), String> {
        self.start_management_using(request, |request, receipts| {
            let request = request.clone();
            tasks::spawn(
                "plugin-management",
                wake,
                CancelToken::default(),
                move || request.perform(receipts),
            )
        })
    }

    fn start_management_using(
        &mut self,
        request: Request,
        spawn: impl FnOnce(&Request, SyncSender<InstallReport>) -> Result<Task<Completed>, TaskError>,
    ) -> Result<(), String> {
        self.action_admission()?;
        let (sender, receipts) = mpsc::sync_channel(SAMPLES.len() + 1);
        let task = match spawn(&request, sender) {
            Ok(task) => task,
            Err(error) => {
                let message = request.failure(&error.to_string());
                self.management.error = Some(message.clone());
                return Err(message);
            }
        };
        self.suspend_discovery_for_management();
        self.management.pending = Some(Pending {
            request,
            task,
            receipts,
            report: InstallReport::default(),
        });
        self.management.error = None;
        Ok(())
    }

    pub(super) fn poll_management(&mut self) -> Option<Update> {
        let pending = self.management.pending.as_mut()?;
        for report in pending.receipts.try_iter() {
            merge_report(&mut pending.report, report);
        }
        let outcome = pending.task.try_outcome()?;
        let mut pending = self.management.pending.take()?;
        for report in pending.receipts.try_iter() {
            merge_report(&mut pending.report, report);
        }
        let mut errors = Vec::new();
        let mut folder = None;
        let unknown = outcome.result.is_err();
        match outcome.result {
            Ok(Completed::Samples(result)) => match result {
                Ok(report) => merge_report(&mut pending.report, report),
                Err(failure) => {
                    errors.push(format!("Sample installation failed: {}", failure.message));
                    merge_report(&mut pending.report, failure.report);
                }
            },
            Ok(Completed::Folder(result)) => match result {
                Ok(()) => {
                    if let Kind::Folder { side } = pending.request.kind {
                        folder = Some((side, pending.request.root.clone()));
                    }
                }
                Err(error) => errors.push(error),
            },
            Err(error) => errors.push(pending.request.failure(&error.to_string())),
        }
        errors.extend(outcome.exit_error.map(|error| error.to_string()));
        if unknown {
            errors.push(
                "Some plugin output may already exist without a final acknowledgment. Inspect the plugins folder before retrying; the request will not be replayed automatically.".into()
            );
        }
        let failed = !errors.is_empty();
        self.management.error = failed.then(|| errors.join("\n"));
        let mut notices = errors;
        match pending.request.kind {
            Kind::Samples => notices.push(pending.report.summary()),
            Kind::Folder { .. } if folder.is_some() => {
                notices.push("The plugins folder is ready.".into())
            }
            Kind::Folder { .. } => {}
        }
        Some(Update {
            root: pending.request.root,
            report: pending.report,
            folder,
            notices,
            failed,
        })
    }
}

fn merge_report(report: &mut InstallReport, newer: InstallReport) {
    for id in newer.installed {
        if !report.installed.contains(&id) {
            report.installed.push(id);
        }
    }
    for id in newer.preserved {
        if !report.preserved.contains(&id) {
            report.preserved.push(id);
        }
    }
}

#[cfg(test)]
mod tests;
