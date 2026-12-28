//! Accepted launch requests outlive their originating view, not the applications they start.

use super::{
    tasks::{self, CancelToken, Task},
    wake::Wake,
};
use crate::platform::system_info::{SystemTool, system_tool};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    File(PathBuf),
    OpenWith(PathBuf),
    Terminal(PathBuf),
    Elevated(Option<PathBuf>),
    Window(PathBuf),
    Explorer(PathBuf),
    Reveal(PathBuf),
    SharingSettings,
}

impl Request {
    fn run(&self) -> Result<(), String> {
        match self {
            Self::File(path) => crate::win::shell_open(path),
            Self::OpenWith(path) => crate::win::shell_verb(path, "openas"),
            Self::Terminal(path) => crate::win::open_terminal(path),
            Self::Elevated(path) => crate::win::relaunch_elevated(path.as_deref()).map(|_| ()),
            Self::Window(path) => crate::update::launch_exe()
                .and_then(|exe| {
                    std::process::Command::new(exe)
                        .arg(crate::services::instance::NEW_WINDOW)
                        .arg(path)
                        .spawn()
                })
                .map(|_| ())
                .map_err(|error| error.to_string()),
            Self::Explorer(path) => std::process::Command::new(system_tool(SystemTool::Explorer)?)
                .arg(path)
                .spawn()
                .map(|_| ())
                .map_err(|error| error.to_string()),
            Self::Reveal(path) => {
                crate::win::reveal_in_explorer(path).map_err(|error| error.to_string())
            }
            Self::SharingSettings => std::process::Command::new(system_tool(SystemTool::Control)?)
                .args([
                    "/name",
                    "Microsoft.NetworkAndSharingCenter",
                    "/page",
                    "Advanced",
                ])
                .spawn()
                .map(|_| ())
                .map_err(|error| error.to_string()),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::File(path) => format!("open \"{}\"", name(path)),
            Self::OpenWith(path) => format!("show Open with for \"{}\"", name(path)),
            Self::Terminal(path) => format!("open a terminal in {}", path.display()),
            Self::Elevated(_) => "start the app as administrator".into(),
            Self::Window(path) => format!("open a new window for {}", path.display()),
            Self::Explorer(path) => format!("open {} in Windows Explorer", path.display()),
            Self::Reveal(path) => format!("select {} in Windows Explorer", path.display()),
            Self::SharingSettings => "open sharing settings".into(),
        }
    }

    fn failure(&self, error: String) -> String {
        match self {
            Self::File(path) => format!("Couldn't open \"{}\": {error}", name(path)),
            Self::OpenWith(path) => {
                format!("Couldn't show Open with for \"{}\": {error}", name(path))
            }
            Self::Window(_) => format!("Couldn't open a new window: {error}"),
            Self::Terminal(_) | Self::Elevated(_) => error,
            Self::Explorer(path) => format!("Couldn't open {}: {error}", path.display()),
            Self::Reveal(path) => {
                format!(
                    "Couldn't select {} in Windows Explorer: {error}",
                    path.display()
                )
            }
            Self::SharingSettings => format!("Couldn't open sharing settings: {error}"),
        }
    }

    fn success(&self) -> Option<&'static str> {
        matches!(self, Self::Explorer(_)).then_some("FTP sites open in Windows Explorer.")
    }
}

fn name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[derive(Debug)]
enum Event {
    Started(usize),
    Returned(usize, Result<(), String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Status {
    Pending,
    Started,
    Returned,
}

struct Entry {
    request: Request,
    status: Status,
}

struct Launching {
    task: Task<()>,
    events: Receiver<Event>,
    entries: Vec<Entry>,
    failed: bool,
}

#[derive(Default)]
pub(crate) struct Update {
    pub notices: Vec<String>,
    pub failed: bool,
}

#[derive(Default)]
pub(crate) struct Launches {
    active: Vec<Launching>,
    closing: bool,
}

impl Launches {
    pub(crate) fn submit(&mut self, requests: Vec<Request>, wake: &Wake) -> Result<(), String> {
        self.submit_with(requests, wake, Request::run)
    }

    fn submit_with(
        &mut self,
        requests: Vec<Request>,
        wake: &Wake,
        mut work: impl FnMut(&Request) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err(
                "Closing is waiting for launch requests. Choose Keep running before opening another application."
                    .into(),
            );
        }
        if requests.is_empty() {
            return Err("Select something to open.".into());
        }
        let requests = Arc::new(requests);
        let worker_requests = requests.clone();
        let cancel = CancelToken::default();
        let worker_cancel = cancel.clone();
        let worker_wake = wake.clone();
        let (tx, events) = mpsc::channel();
        let task = tasks::spawn("external-launch", wake, cancel, move || {
            for (index, request) in worker_requests.iter().enumerate() {
                if worker_cancel.is_cancelled() {
                    eprintln!(
                        "External launch ownership ended; unstarted requests were cancelled."
                    );
                    return;
                }
                if !send(&tx, Event::Started(index)) {
                    return;
                }
                let result = work(request);
                if !send(&tx, Event::Returned(index, result)) {
                    return;
                }
                worker_wake.request();
            }
        })
        .map_err(|error| error.to_string())?;
        self.active.push(Launching {
            task,
            events,
            entries: requests
                .iter()
                .cloned()
                .map(|request| Entry {
                    request,
                    status: Status::Pending,
                })
                .collect(),
            failed: false,
        });
        Ok(())
    }

    pub(crate) fn is_busy(&self) -> bool {
        !self.active.is_empty()
    }

    pub(crate) fn block_new(&mut self) {
        self.closing = true;
    }

    pub(crate) fn keep_running(&mut self) {
        self.closing = false;
    }

    pub(crate) fn poll(&mut self) -> Update {
        let mut update = Update::default();
        let mut index = 0;
        while let Some(launching) = self.active.get_mut(index) {
            let outcome = launching.task.try_outcome();
            launching.drain(&mut update.notices);
            if let Some(outcome) = outcome {
                let errors = outcome
                    .result
                    .err()
                    .into_iter()
                    .chain(outcome.exit_error)
                    .map(|error| error.to_string())
                    .collect();
                update.failed |= launching.finish(errors, &mut update.notices);
                self.active.remove(index);
            } else {
                index += 1;
            }
        }
        update
    }
}

fn send(tx: &Sender<Event>, event: Event) -> bool {
    if let Err(lost) = tx.send(event) {
        eprintln!("Couldn't report external launch progress: {:?}", lost.0);
        false
    } else {
        true
    }
}

impl Launching {
    fn drain(&mut self, notices: &mut Vec<String>) {
        for event in self.events.try_iter() {
            let index = match event {
                Event::Started(index) | Event::Returned(index, _) => index,
            };
            let Some(entry) = self.entries.get_mut(index) else {
                self.failed = true;
                notices.push(format!(
                    "The external launch worker reported an unknown request {index}."
                ));
                continue;
            };
            match event {
                Event::Started(_) => entry.status = Status::Started,
                Event::Returned(_, result) => {
                    entry.status = Status::Returned;
                    if let Err(error) = result {
                        self.failed = true;
                        notices.push(entry.request.failure(error));
                    } else if let Some(notice) = entry.request.success() {
                        notices.push(notice.into());
                    }
                }
            }
        }
    }

    fn finish(&self, mut errors: Vec<String>, notices: &mut Vec<String>) -> bool {
        let returned = self
            .entries
            .iter()
            .filter(|entry| entry.status == Status::Returned)
            .count();
        if returned != self.entries.len() && errors.is_empty() {
            errors.push("The worker stopped without all completion reports.".into());
        }
        let failed = self.failed || !errors.is_empty();
        if !errors.is_empty() {
            notices.push(format!(
                "The external launch worker stopped after {returned} of {} requests returned results:\n{}",
                self.entries.len(),
                errors.join("\n")
            ));
        }
        for entry in &self.entries {
            if entry.status == Status::Started {
                notices.push(format!(
                    "The request to {} has no confirmed outcome; it may already have started. Check before retrying.",
                    entry.request.label()
                ));
            }
        }
        let pending = self.entries.len()
            - returned
            - self
                .entries
                .iter()
                .filter(|entry| entry.status == Status::Started)
                .count();
        if pending != 0 {
            notices.push(format!(
                "{pending} accepted launch request(s) were not started."
            ));
        }
        failed
    }
}

#[cfg(test)]
mod tests;
