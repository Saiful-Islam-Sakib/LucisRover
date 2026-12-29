use std::{
    collections::HashMap,
    sync::mpsc::{self, Receiver, SyncSender},
};

use crate::services::tasks::{self, CancelToken, Task, TaskError, Wake};

use super::{
    Comp, Info, Presence, State, detect_all, install, long_paths_enabled, presence, updates,
};

#[derive(Clone, Copy)]
pub(super) enum Kind {
    Install(Comp),
    InstallMissing(&'static [Comp]),
    UpdateAll,
    LongPaths,
}

pub(super) struct Request {
    pub(super) kind: Kind,
    info: Option<HashMap<Comp, Info>>,
    available: HashMap<Comp, String>,
    checked: bool,
}

impl Request {
    pub(super) fn new(kind: Kind, state: &State) -> Self {
        Self {
            kind,
            info: (state.detected && !matches!(kind, Kind::InstallMissing(_)))
                .then(|| state.info.clone()),
            available: state.available.clone(),
            checked: state.checked_updates && state.detected,
        }
    }

    fn label(&self) -> String {
        match self.kind {
            Kind::Install(comp) => progress(
                comp,
                self.info
                    .as_ref()
                    .and_then(|info| info.get(&comp))
                    .is_some_and(Info::installed),
            ),
            Kind::InstallMissing(_) => "Checking required components before installation...".into(),
            Kind::UpdateAll => "Updating components…".into(),
            Kind::LongPaths => "Allowing long paths… Windows will ask for permission.".into(),
        }
    }

    fn expected(&self) -> Option<Vec<Comp>> {
        match self.kind {
            Kind::Install(comp) => Some(vec![comp]),
            Kind::InstallMissing(_) => None,
            Kind::LongPaths => Some(Vec::new()),
            Kind::UpdateAll if self.checked => Some(
                Comp::ALL
                    .into_iter()
                    .filter(|comp| {
                        self.info
                            .as_ref()
                            .and_then(|info| info.get(comp))
                            .is_some_and(Info::installed)
                            && self.available.contains_key(comp)
                    })
                    .collect(),
            ),
            Kind::UpdateAll => None,
        }
    }

    fn perform(
        self,
        mut publish: impl FnMut(Receipt) -> Result<(), String>,
        backend: &mut impl Backend,
    ) -> Completion {
        if matches!(self.kind, Kind::LongPaths) {
            let result = backend.enable_long_paths();
            let confirmed = match &result {
                Ok(true) => Ok(Vec::new()),
                Ok(false) => Err("Windows didn't save the long-path setting.".into()),
                Err(error) => Err(error.clone()),
            };
            publish(Receipt::LongPaths(result))?;
            return confirmed;
        }
        let info = match self.info {
            Some(info) => info,
            None => {
                let info = backend.detect();
                publish(Receipt::Detected(info.clone()))?;
                info
            }
        };
        let targets = match self.kind {
            Kind::Install(comp) => vec![comp],
            Kind::InstallMissing(comps) => {
                let mut missing = Vec::new();
                for &comp in comps {
                    let selected = info.get(&comp).ok_or_else(|| {
                        format!(
                            "{} presence was not checked. No installer was started.",
                            comp.label()
                        )
                    })?;
                    match presence(Some(selected), true) {
                        Presence::Missing => {
                            if !missing.contains(&comp) {
                                missing.push(comp);
                            }
                        }
                        Presence::Failed(error) => {
                            return Err(format!(
                                "{} presence is unconfirmed: {error}. No installer was started.",
                                comp.label()
                            ));
                        }
                        Presence::Unknown => {
                            return Err(format!(
                                "{} presence is unconfirmed. No installer was started.",
                                comp.label()
                            ));
                        }
                        Presence::Installed => {}
                    }
                }
                missing
            }
            Kind::UpdateAll => {
                let available = if self.checked {
                    self.available
                } else {
                    let report = backend.check(&info);
                    let result = report.message();
                    let available = report.available.clone();
                    publish(Receipt::Checked(report))?;
                    result?;
                    available
                };
                Comp::ALL
                    .into_iter()
                    .filter(|comp| {
                        info.get(comp).is_some_and(Info::installed) && available.contains_key(comp)
                    })
                    .collect()
            }
            Kind::LongPaths => unreachable!(),
        };
        publish(Receipt::Planned(targets.clone()))?;
        for &comp in &targets {
            let selected = info.get(&comp).cloned().unwrap_or_default();
            publish(Receipt::Starting(comp, selected.installed()))?;
            let result = backend.install(comp, &selected);
            let error = result.as_ref().err().cloned();
            publish(Receipt::Installed(comp, result))?;
            if let Some(error) = error {
                return Err(format!("{}: {error}", comp.label()));
            }
        }
        Ok(targets)
    }
}

trait Backend {
    fn detect(&mut self) -> HashMap<Comp, Info>;
    fn check(&mut self, info: &HashMap<Comp, Info>) -> updates::UpdateCheck;
    fn install(&mut self, comp: Comp, info: &Info) -> Result<install::InstallOutcome, String>;
    fn enable_long_paths(&mut self) -> Result<bool, String>;
}

struct Native;

impl Backend for Native {
    fn detect(&mut self) -> HashMap<Comp, Info> {
        detect_all(None)
    }

    fn check(&mut self, info: &HashMap<Comp, Info>) -> updates::UpdateCheck {
        updates::check(info, None)
    }

    fn install(&mut self, comp: Comp, info: &Info) -> Result<install::InstallOutcome, String> {
        install::install(comp, info)
    }

    fn enable_long_paths(&mut self) -> Result<bool, String> {
        install::elevated(
            crate::platform::system_info::SystemTool::Reg,
            r"add HKLM\SYSTEM\CurrentControlSet\Control\FileSystem /v LongPathsEnabled /t REG_DWORD /d 1 /f",
        )?;
        long_paths_enabled()
    }
}

pub(super) enum Receipt {
    Detected(HashMap<Comp, Info>),
    Checked(updates::UpdateCheck),
    Planned(Vec<Comp>),
    Starting(Comp, bool),
    Installed(Comp, Result<install::InstallOutcome, String>),
    LongPaths(Result<bool, String>),
}

pub(super) type Completion = Result<Vec<Comp>, String>;

pub(super) fn spawn(
    request: Request,
    receipts: SyncSender<Receipt>,
    wake: &Wake,
) -> Result<Task<Completion>, TaskError> {
    let progress = wake.clone();
    tasks::spawn(
        "component-installation",
        wake,
        CancelToken::default(),
        move || {
            request.perform(
            |receipt| {
                receipts.send(receipt).map_err(|_| {
                    "The installer receipt receiver stopped. Effects may be unconfirmed; inspect components before retrying. This request was not replayed.".to_owned()
                })?;
                progress.request();
                Ok(())
            },
            &mut Native,
        )
        },
    )
}

struct Pending {
    kind: Kind,
    task: Task<Completion>,
    receipts: Receiver<Receipt>,
    finished: Vec<Comp>,
    expected: Option<Vec<Comp>>,
    active: Option<Comp>,
    setting_confirmed: bool,
    warnings: Vec<String>,
    errors: Vec<String>,
    label: String,
}

impl Pending {
    fn drain(&mut self, state: &mut State) {
        for receipt in self.receipts.try_iter() {
            match receipt {
                Receipt::Detected(info) => state.apply_detection(info),
                Receipt::Checked(report) => {
                    if let Err(error) = state.apply_check(report) {
                        push_error(&mut self.errors, error);
                    }
                }
                Receipt::Planned(targets) => {
                    if self
                        .expected
                        .as_ref()
                        .is_some_and(|expected| expected != &targets)
                    {
                        push_error(&mut self.errors, "The installer returned a different target plan. Inspect its outcome before retrying.".into());
                    }
                    self.expected = Some(targets);
                }
                Receipt::Starting(comp, installed) => {
                    state.invalidate(comp, false);
                    self.active = Some(comp);
                    self.label = progress(comp, installed);
                }
                Receipt::Installed(comp, Ok(outcome)) => {
                    state.invalidate(comp, true);
                    self.active = None;
                    self.finished.push(comp);
                    self.warnings.extend(outcome.warnings);
                }
                Receipt::Installed(comp, Err(error)) => {
                    state.invalidate(comp, false);
                    self.active = None;
                    push_error(&mut self.errors, format!("{}: {error}", comp.label()));
                }
                Receipt::LongPaths(result) => {
                    self.setting_confirmed = matches!(result, Ok(true));
                    state.long_paths = Some(result);
                }
            }
        }
    }

    fn summary(&self) -> String {
        let message = match self.kind {
            Kind::LongPaths if self.setting_confirmed => {
                "Windows long-path support is on. Compatible programs can use it after restarting."
                    .to_owned()
            }
            Kind::LongPaths => String::new(),
            _ if !self.finished.is_empty() => format!(
                "Installers finished: {}.",
                self.finished
                    .iter()
                    .map(|comp| comp.label())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Kind::InstallMissing(_) if self.errors.is_empty() => {
                "Required components were already present. No installer was started.".into()
            }
            _ if self.errors.is_empty() => {
                "No component updates were reported for installed components.".to_owned()
            }
            _ => String::new(),
        };
        install::InstallOutcome {
            warnings: self.warnings.clone(),
        }
        .message(message)
    }
}

#[derive(Default)]
pub(super) struct Management {
    queued: Option<Request>,
    pending: Option<Pending>,
}

pub(super) struct Update {
    pub(super) failed: bool,
    pub(super) notice: String,
}

impl Management {
    pub(super) fn is_busy(&self) -> bool {
        self.queued.is_some() || self.pending.is_some()
    }

    pub(super) fn label(&self, reads_running: bool) -> Option<String> {
        self.pending
            .as_ref()
            .map(|pending| pending.label.clone())
            .or_else(|| {
                self.queued.as_ref().map(|request| {
                    if reads_running {
                        "Waiting for component checks to stop before installation…".into()
                    } else {
                        request.label()
                    }
                })
            })
    }

    pub(super) fn enqueue(&mut self, request: Request) {
        self.queued = Some(request);
    }

    pub(super) fn poll_using(
        &mut self,
        state: &mut State,
        reads_running: bool,
        wake: &Wake,
        spawn: impl FnOnce(Request, SyncSender<Receipt>, &Wake) -> Result<Task<Completion>, TaskError>,
    ) -> Option<Update> {
        if let Some(pending) = &mut self.pending {
            pending.drain(state);
            let outcome = pending.task.try_outcome()?;
            let mut pending = self.pending.take()?;
            pending.drain(state);
            let mut unknown = outcome.result.is_err()
                && (pending.active.is_some()
                    || matches!(pending.kind, Kind::LongPaths) && !pending.setting_confirmed);
            match outcome.result {
                Ok(Ok(expected)) => {
                    unknown = expected != pending.finished
                        || pending.expected.as_ref() != Some(&expected)
                        || pending.active.is_some()
                        || matches!(pending.kind, Kind::LongPaths) && !pending.setting_confirmed;
                }
                Ok(Err(error)) => push_error(&mut pending.errors, error),
                Err(error) => push_error(&mut pending.errors, error.to_string()),
            }
            if let Some(error) = outcome.exit_error {
                push_error(&mut pending.errors, error.to_string());
            }
            if unknown {
                for comp in Comp::ALL {
                    state.invalidate(comp, false);
                }
                if matches!(pending.kind, Kind::LongPaths) && !pending.setting_confirmed {
                    state.long_paths = Some(Err(
                        "The long-path setting change wasn't fully acknowledged. Recheck Windows settings before retrying.".into()
                    ));
                }
                push_error(
                    &mut pending.errors,
                    "Some installer effects may be partial or unconfirmed. Recheck components before retrying; this request was not replayed.".into(),
                );
            }
            let failed = !pending.errors.is_empty();
            let summary = pending.summary();
            let notice = [summary, pending.errors.join("\n")]
                .into_iter()
                .filter(|part| !part.is_empty())
                .collect::<Vec<_>>()
                .join("\n");
            state.message = Some(if failed {
                Err(notice.clone())
            } else {
                Ok(notice.clone())
            });
            state.installation_result = state.message.clone();
            return Some(Update { failed, notice });
        }
        if !reads_running && let Some(request) = self.queued.take() {
            let label = request.label();
            let kind = request.kind;
            let expected = request.expected();
            // The complete five-component batch fits even before the UI drains its FIFO.
            let (sender, receipts) = mpsc::sync_channel(Comp::ALL.len() * 2 + 3);
            match spawn(request, sender, wake) {
                Ok(task) => {
                    self.pending = Some(Pending {
                        kind,
                        task,
                        receipts,
                        finished: Vec::new(),
                        expected,
                        active: None,
                        setting_confirmed: false,
                        warnings: Vec::new(),
                        errors: Vec::new(),
                        label,
                    });
                }
                Err(error) => {
                    let notice = format!("{error}\nNo component installer task was started.");
                    state.message = Some(Err(notice.clone()));
                    state.installation_result = state.message.clone();
                    return Some(Update {
                        failed: true,
                        notice,
                    });
                }
            }
        }
        None
    }
}

fn progress(comp: Comp, installed: bool) -> String {
    format!(
        "{} {}…{}",
        if installed { "Updating" } else { "Installing" },
        comp.label(),
        if comp.needs_admin() {
            " Windows may ask for permission."
        } else {
            ""
        }
    )
}

fn push_error(errors: &mut Vec<String>, error: String) {
    if !errors.contains(&error) {
        errors.push(error);
    }
}

#[cfg(test)]
mod tests;
