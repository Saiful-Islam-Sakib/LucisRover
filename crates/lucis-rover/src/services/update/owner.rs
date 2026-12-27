use std::{
    cmp::Ordering,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

use crate::services::tasks::{self, CancelToken, Task, TaskError, Wake};

use super::{Installed, Manifest, Source, VERSION};

pub struct Request {
    pub source: Result<Source, String>,
    pub install: bool,
    pub background: bool,
}

enum Work {
    Check(Request),
    Housekeeping(usize),
    Switch(String, bool),
    Restore(bool),
}

#[derive(Clone, Copy)]
enum Kind {
    Check,
    Housekeeping,
    Switch,
    Restore,
}

enum Event {
    Progress(String),
    Available(Option<Manifest>),
    Installed(Vec<Installed>),
    Ready(String),
    Notice(String),
    Cleanup(Vec<String>),
    RestoreResolved(bool),
}

#[derive(Debug)]
enum Done {
    Checked(String),
    Housekept,
    Switched,
    RestoreRearmed,
    RestoreCancelled,
}

type Completion = Result<Done, String>;

struct Pending {
    task: Task<Completion>,
    events: Receiver<Event>,
    kind: Kind,
    /// Startup housekeeping and background checks the user didn't start.
    quiet: bool,
}

#[derive(Default)]
pub struct State {
    pub busy: Option<String>,
    pub message: Option<Result<String, String>>,
    pub available: Option<Manifest>,
    pub checked: bool,
    pub ready: Option<String>,
    pub installed: Vec<Installed>,
    pub requests_blocked: bool,
    pub restore_issue: Option<String>,
    pub health_issue: Option<String>,
    pub cleanup_notes: Vec<String>,
}

pub struct Updater {
    pub state: State,
    pending: Option<Pending>,
    startup: Option<Request>,
    wake: Wake,
    closing: bool,
    startup_notice: Option<String>,
}

#[derive(Default)]
pub struct Update {
    pub notices: Vec<String>,
    pub failed: bool,
    pub switched: bool,
}

impl Updater {
    pub fn new(wake: &Wake) -> Self {
        let restore_issue = super::restore_error().cloned();
        Self {
            state: State {
                restore_issue: restore_issue.clone(),
                ..State::default()
            },
            pending: None,
            startup: None,
            wake: wake.clone(),
            closing: false,
            startup_notice: restore_issue,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.pending.is_some()
    }

    /// Busy with a request the user started, as opposed to startup or background upkeep.
    pub fn user_busy(&self) -> bool {
        self.pending.as_ref().is_some_and(|pending| !pending.quiet)
    }

    pub fn report_health_issue(&mut self, issue: String) {
        if let Some(notice) = &mut self.startup_notice {
            notice.push('\n');
            notice.push_str(&issue);
        } else {
            self.startup_notice = Some(issue.clone());
        }
        self.state.health_issue = Some(issue);
    }

    pub fn startup(&mut self, keep: usize, request: Option<Request>) -> Result<(), String> {
        self.start(Work::Housekeeping(keep))?;
        self.startup = request;
        Ok(())
    }

    pub fn check(
        &mut self,
        source: Result<Source, String>,
        install: bool,
        background: bool,
    ) -> Result<(), String> {
        self.start(Work::Check(Request {
            source,
            install,
            background,
        }))
    }

    pub fn switch(&mut self, version: String, restore: bool) -> Result<(), String> {
        self.start(Work::Switch(version, restore))
    }

    pub fn resolve_restore(&mut self, retry: bool) -> Result<(), String> {
        self.start(Work::Restore(retry))
    }

    fn start(&mut self, work: Work) -> Result<(), String> {
        self.start_using(work, spawn)
    }

    fn start_using(
        &mut self,
        work: Work,
        spawn: impl FnOnce(Work, SyncSender<Event>, &Wake) -> Result<Task<Completion>, TaskError>,
    ) -> Result<(), String> {
        if self.closing {
            return Err("Choose Keep running before starting another app update request.".into());
        }
        if self.is_busy() {
            return Err("Wait for the accepted app update request to finish.".into());
        }
        if self.state.restore_issue.is_some() && !matches!(work, Work::Restore(_)) {
            return Err(
                "Resolve the paused configuration restore in Settings > Updates before starting another app update request.".into(),
            );
        }
        let (kind, label) = match &work {
            Work::Check(_) => (Kind::Check, "Checking for updates…"),
            Work::Housekeeping(_) => (Kind::Housekeeping, "Cleaning old app versions…"),
            Work::Switch(_, _) => (Kind::Switch, "Saving the app version choice…"),
            Work::Restore(true) => (
                Kind::Restore,
                "Preparing the retained configuration restore…",
            ),
            Work::Restore(false) => (Kind::Restore, "Preserving the cancelled restore request…"),
        };
        let quiet = match &work {
            Work::Housekeeping(_) => true,
            Work::Check(request) => request.background && !request.install,
            _ => false,
        };
        let (sender, events) = mpsc::sync_channel(8);
        let task = match spawn(work, sender, &self.wake) {
            Ok(task) => task,
            Err(error) => {
                let error = error.to_string();
                self.state.message = Some(Err(error.clone()));
                return Err(error);
            }
        };
        self.pending = Some(Pending {
            task,
            events,
            kind,
            quiet,
        });
        self.state.message = None;
        self.state.busy = Some(label.into());
        Ok(())
    }

    pub fn begin_shutdown(&mut self) {
        self.closing = true;
        self.startup = None;
        self.state.requests_blocked = true;
    }

    pub fn keep_running(&mut self) {
        self.closing = false;
        self.state.requests_blocked = false;
    }

    fn drain(&mut self, update: &mut Update) {
        let Some(pending) = &self.pending else { return };
        for event in pending.events.try_iter() {
            match event {
                Event::Progress(label) => self.state.busy = Some(label),
                Event::Available(manifest) => self.state.available = manifest,
                Event::Installed(installed) => self.state.installed = installed,
                Event::Ready(version) => self.state.ready = Some(version),
                Event::Notice(notice) => update.notices.push(notice),
                Event::Cleanup(notes) => {
                    update.notices.extend(notes.iter().cloned());
                    self.state.cleanup_notes = notes;
                }
                Event::RestoreResolved(restart) => {
                    self.state.restore_issue = None;
                    if restart {
                        self.state.ready = Some(VERSION.into());
                    }
                }
            }
        }
    }

    pub fn poll(&mut self) -> Update {
        self.poll_using(spawn)
    }

    fn poll_using(
        &mut self,
        spawn: impl FnOnce(Work, SyncSender<Event>, &Wake) -> Result<Task<Completion>, TaskError>,
    ) -> Update {
        let mut update = Update::default();
        if let Some(notice) = self.startup_notice.take() {
            update.notices.push(notice);
            update.failed = true;
        }
        self.drain(&mut update);
        let outcome = self.pending.as_mut().and_then(|pending| {
            pending
                .task
                .try_outcome()
                .map(|outcome| (pending.kind, outcome))
        });
        if let Some((kind, outcome)) = outcome {
            self.drain(&mut update);
            self.pending = None;
            self.state.busy = None;
            self.state.checked |= matches!(kind, Kind::Check);
            let mut errors = Vec::new();
            match outcome.result {
                Ok(Ok(Done::Checked(message))) => self.state.message = Some(Ok(message)),
                Ok(Ok(Done::Housekept)) => {}
                Ok(Ok(Done::Switched | Done::RestoreRearmed)) => {
                    update.switched = true;
                    if matches!(kind, Kind::Restore) {
                        self.state.restore_issue = None;
                    }
                }
                Ok(Ok(Done::RestoreCancelled)) => {
                    self.state.restore_issue = None;
                    self.state.message = Some(Ok(
                        "Current settings were kept. The cancelled restore request and prior archives were preserved.".into(),
                    ));
                }
                Ok(Err(error)) => errors.push(error),
                Err(error) => errors.push(format!(
                    "{error}. App update effects are unconfirmed; inspect installed versions before retrying. The request was not replayed."
                )),
            }
            errors.extend(outcome.exit_error.map(|error| error.to_string()));
            if !errors.is_empty() {
                let error = errors.join("\n");
                self.state.message = Some(Err(error.clone()));
                update.notices.push(error);
                update.failed = true;
                update.switched = false;
                self.startup = None;
            }
            if !self.closing
                && let Some(request) = self.startup.take()
                && let Err(error) = self.start_using(Work::Check(request), spawn)
            {
                update.failed = true;
                update.notices.push(error);
            }
        }
        if self.is_busy() {
            self.wake.request_after(Duration::from_millis(100));
        }
        update
    }
}

fn emit(sender: &SyncSender<Event>, wake: &Wake, event: Event) -> Result<(), String> {
    sender
        .send(event)
        .map_err(|_| "The app update result owner closed; effects are unconfirmed.".to_owned())?;
    wake.request();
    Ok(())
}

fn spawn(
    work: Work,
    sender: SyncSender<Event>,
    wake: &Wake,
) -> Result<Task<Completion>, TaskError> {
    let worker_wake = wake.clone();
    tasks::spawn("app-update", wake, CancelToken::default(), move || {
        let result = match work {
            Work::Check(request) => check(request, &sender, &worker_wake),
            Work::Housekeeping(keep) => super::housekeeping(keep).and_then(|notes| {
                emit(&sender, &worker_wake, Event::Cleanup(notes)).map(|()| Done::Housekept)
            }),
            Work::Switch(version, restore) => {
                super::switch_to(&version, restore).map(|()| Done::Switched)
            }
            Work::Restore(retry) => super::resolve_restore(retry).map(|restart| {
                if restart {
                    Done::RestoreRearmed
                } else {
                    Done::RestoreCancelled
                }
            }),
        };
        if let Ok(done @ (Done::RestoreRearmed | Done::RestoreCancelled)) = &result {
            emit(
                &sender,
                &worker_wake,
                Event::RestoreResolved(matches!(done, Done::RestoreRearmed)),
            )?;
        }
        complete_with_inventory(result, super::installed(), &sender, &worker_wake)
    })
}

fn complete_with_inventory(
    result: Completion,
    inventory: Result<Vec<Installed>, String>,
    sender: &SyncSender<Event>,
    wake: &Wake,
) -> Completion {
    let refreshed = inventory.and_then(|rows| emit(sender, wake, Event::Installed(rows)));
    match (result, refreshed) {
        (Ok(done), Ok(())) => Ok(done),
        (Err(error), Ok(())) => Err(error),
        (Ok(_), Err(error)) => Err(format!("Couldn't refresh installed versions: {error}")),
        (Err(error), Err(refresh)) => Err(format!(
            "{error}\nCouldn't refresh installed versions: {refresh}"
        )),
    }
}

fn check(request: Request, sender: &SyncSender<Event>, wake: &Wake) -> Completion {
    let (manifest, base) = super::fetch_manifest(&request.source?)?;
    if let Some(layout) = super::layout() {
        let mut trust = super::TrustStore::open(layout)?;
        if let Ok((_, serial)) =
            super::signing_key(&manifest, &super::public_key(), trust.minimum())
        {
            trust.raise(serial)?;
        }
    }
    if super::cmp_versions(&manifest.version, VERSION) != Ordering::Greater {
        emit(sender, wake, Event::Available(None))?;
        return Ok(Done::Checked(format!(
            "Lucis Rover {VERSION} is the latest version."
        )));
    }
    let version = manifest.version.clone();
    emit(sender, wake, Event::Available(Some(manifest.clone())))?;
    let Some(layout) = super::layout().filter(|_| request.install) else {
        if request.background {
            emit(
                sender,
                wake,
                Event::Notice(format!(
                    "Lucis Rover {version} is available. Install it from Settings › Updates."
                )),
            )?;
        }
        return Ok(Done::Checked(format!(
            "Lucis Rover {version} is available."
        )));
    };
    super::install(layout, &manifest, &base, &|label| {
        emit(sender, wake, Event::Progress(label))
    })?;
    emit(sender, wake, Event::Ready(version.clone()))?;
    if request.background {
        emit(
            sender,
            wake,
            Event::Notice(format!(
                "Lucis Rover {version} was installed and opens the next time you start the app."
            )),
        )?;
    }
    Ok(Done::Checked(format!(
        "Lucis Rover {version} is installed. Restart to start using it."
    )))
}

#[cfg(test)]
mod tests;
