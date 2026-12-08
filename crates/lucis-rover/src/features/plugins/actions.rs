use super::state::PluginState;
use crate::services::{
    operation_changes::Changes,
    plugins::execute,
    tasks::{self, CancelToken, Task, TaskError, Wake},
};
use lucis_rover_plugins as mp;
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub(super) struct Intent {
    pub(super) action: mp::Action,
    pub(super) plugin_dir: PathBuf,
    pub(super) items: Vec<mp::Item>,
    pub(super) dir: PathBuf,
}

impl Intent {
    fn perform(&self) -> Result<String, String> {
        let runs = mp::plan(&self.action, &self.items, &self.dir, &self.plugin_dir);
        execute(&runs, self.action.window)
    }

    fn failure(&self, error: &str) -> String {
        format!("{} failed: {error}", self.action.title)
    }

    pub(super) fn output(&self, text: &str) -> Output {
        if self.action.window {
            return Output {
                notice: (self.action.output != mp::Output::None).then(|| {
                    format!(
                        "{} started. Windowed programs run independently; output is not captured.",
                        self.action.title
                    )
                }),
                clipboard: None,
            };
        }
        match self.action.output {
            mp::Output::None => Output::default(),
            mp::Output::Notify => Output {
                notice: Some(
                    text.lines()
                        .map(str::trim)
                        .find(|line| !line.is_empty())
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("{} finished.", self.action.title)),
                ),
                clipboard: None,
            },
            mp::Output::Clipboard => {
                let text = text.trim_end();
                if text.is_empty() {
                    return Output {
                        notice: Some(format!("{} gave no output.", self.action.title)),
                        clipboard: None,
                    };
                }
                let first = text.lines().next().unwrap_or_default();
                let short: String = first.chars().take(48).collect();
                let more = if short.len() < first.len() || text.lines().count() > 1 {
                    "\u{2026}"
                } else {
                    ""
                };
                Output {
                    notice: Some(format!("Copied: {short}{more}")),
                    clipboard: Some(text.to_owned()),
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Output {
    pub(super) notice: Option<String>,
    pub(super) clipboard: Option<String>,
}

struct Pending {
    intent: Intent,
    task: Task<Result<String, String>>,
}

#[derive(Default)]
pub(super) struct Actions {
    pending: Option<Pending>,
    closing: bool,
    error: Option<String>,
}

pub(super) struct Update {
    pub(super) intent: Intent,
    pub(super) result: Option<Result<String, String>>,
    pub(super) notices: Vec<String>,
    pub(super) failed: bool,
}

impl Update {
    pub(super) fn changes(&self) -> Option<Changes> {
        if !self.failed && !self.intent.action.refresh {
            return None;
        }
        let mut changes = Changes::default();
        changes.include(&self.intent.dir);
        for item in &self.intent.items {
            changes.include(&item.path);
        }
        Some(changes)
    }
}

impl PluginState {
    pub(crate) fn actions_running(&self) -> bool {
        self.actions.pending.is_some() || self.management_running()
    }

    pub(crate) fn action_label(&self) -> Option<&str> {
        self.actions
            .pending
            .as_ref()
            .map(|pending| pending.intent.action.title.as_str())
            .or_else(|| self.management_label())
    }

    pub(crate) fn action_error(&self) -> Option<&str> {
        self.actions.error.as_deref()
    }

    pub(crate) fn block_actions(&mut self) {
        self.actions.closing = true;
        self.close_discovery();
    }

    pub(crate) fn resume_actions(&mut self) {
        self.actions.closing = false;
    }

    pub(super) fn requests_blocked(&self) -> bool {
        self.actions.closing
    }

    pub(super) fn action_admission(&self) -> Result<(), String> {
        if self.actions.closing {
            Err("Choose Keep running before starting another plugin action.".into())
        } else if self.actions.pending.is_some() {
            Err("Wait for the current plugin action to finish before starting another.".into())
        } else if self.management_running() {
            Err("Wait for plugin installation or folder creation to finish before starting another plugin request.".into())
        } else {
            Ok(())
        }
    }

    pub(super) fn start_action(&mut self, intent: Intent, wake: &Wake) -> Result<(), String> {
        self.start_action_using(intent, |intent| {
            let intent = intent.clone();
            tasks::spawn("plugin-action", wake, CancelToken::default(), move || {
                intent.perform()
            })
        })
    }

    fn start_action_using(
        &mut self,
        intent: Intent,
        spawn: impl FnOnce(&Intent) -> Result<Task<Result<String, String>>, TaskError>,
    ) -> Result<(), String> {
        self.action_admission()?;
        let task = match spawn(&intent) {
            Ok(task) => task,
            Err(error) => {
                let error = intent.failure(&error.to_string());
                self.actions.error = Some(error.clone());
                return Err(error);
            }
        };
        self.actions.pending = Some(Pending { intent, task });
        self.actions.error = None;
        Ok(())
    }

    pub(super) fn poll_actions(&mut self) -> Option<Update> {
        let outcome = self.actions.pending.as_mut()?.task.try_outcome()?;
        let pending = self.actions.pending.take()?;
        let mut notices = Vec::new();
        let result = match outcome.result {
            Ok(result) => Some(result),
            Err(error) => {
                notices.push(pending.intent.failure(&error.to_string()));
                None
            }
        };
        if let Some(Err(error)) = &result {
            notices.push(pending.intent.failure(error));
        }
        notices.extend(outcome.exit_error.map(|error| error.to_string()));
        let failed = !notices.is_empty();
        if result.as_ref().is_none_or(Result::is_err) {
            notices.push(
                "The plugin action may already have changed files or started programs. Inspect the selected files and action folder before retrying; it will not be replayed automatically.".into()
            );
        }
        self.actions.error = failed.then(|| notices.join("\n"));
        Some(Update {
            intent: pending.intent,
            result,
            notices,
            failed,
        })
    }
}

#[cfg(test)]
mod tests;
