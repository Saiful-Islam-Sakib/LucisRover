use super::state::Properties;
use crate::{
    props,
    services::{
        operation_changes::Changes,
        tasks::{self, CancelToken, Task, Wake},
    },
};
use std::{path::PathBuf, sync::Arc};

pub(super) enum Change {
    Attr(u32, bool),
    Unblock,
    Linux,
}

pub(super) struct Request {
    pub(super) path: PathBuf,
    pub(super) action: Action,
    target: Option<Arc<lucis_rover_platform::fs::FileReference>>,
}

pub(super) enum Action {
    Attr(u32, bool),
    Unblock,
    Linux {
        distro: String,
        path: String,
        reviewed: Box<crate::wsl::LinuxMeta>,
        mode: Option<u32>,
        owner: Option<(String, String)>,
        recursive: bool,
        as_root: bool,
    },
}

impl Request {
    pub(super) fn run(self) -> Result<(), String> {
        match self.action {
            Action::Attr(flag, on) => props::set_attr_guarded(
                self.target
                    .as_ref()
                    .ok_or("Refresh Properties to retain the edit target before changing it.")?,
                &self.path,
                flag,
                on,
            )
            .map_err(|error| format!("Couldn't change the attributes: {error}")),
            Action::Unblock => props::unblock_guarded(
                self.target
                    .as_ref()
                    .ok_or("Refresh Properties to retain the edit target before changing it.")?,
                &self.path,
            )
            .map_err(|error| format!("Couldn't unblock the file: {error}")),
            Action::Linux {
                distro,
                path,
                reviewed,
                mode,
                owner,
                recursive,
                as_root,
            } => crate::wsl::set_linux_meta(
                &distro,
                &path,
                &reviewed,
                mode,
                owner
                    .as_ref()
                    .map(|(user, group)| (user.as_str(), group.as_str())),
                recursive,
                as_root,
            ),
        }
    }
}

pub(super) struct Editing {
    path: PathBuf,
    task: Task<Result<(), String>>,
}

pub(super) struct Completion {
    pub(super) changes: Changes,
    pub(super) path: PathBuf,
    pub(super) notice: Option<String>,
    pub(super) failed: bool,
}

impl Properties {
    pub(crate) fn is_editing(&self) -> bool {
        self.editing.is_some()
    }

    pub(super) fn accepts_edits(&self) -> bool {
        !self.closing
            && !self.is_editing()
            && self.window.as_ref().is_some_and(|window| {
                !window.edit_blocked
                    && window
                        .facts
                        .item
                        .as_ref()
                        .is_some_and(|item| item.linux.is_some() || item.edit_target.is_some())
            })
    }

    pub(crate) fn block_edits(&mut self) {
        self.closing = true;
    }

    pub(crate) fn keep_running(&mut self) {
        self.closing = false;
    }

    pub(super) fn submit(&mut self, change: Change, wake: &Wake) -> Result<(), String> {
        self.submit_with(change, wake, Request::run)
    }

    pub(super) fn submit_with(
        &mut self,
        change: Change,
        wake: &Wake,
        work: impl FnOnce(Request) -> Result<(), String> + Send + 'static,
    ) -> Result<(), String> {
        if self.closing {
            return Err(
                "Closing is waiting for Properties changes. Choose Keep running before changing more properties.".into(),
            );
        }
        if self.is_editing() {
            return Err("Wait for the current Properties change to finish.".into());
        }
        let window = self.window.as_ref().ok_or("Open Properties first.")?;
        if window.edit_blocked {
            return Err(
                "Refresh these properties and inspect the file or folder before trying another change.".into(),
            );
        }
        let [path] = window.paths.as_slice() else {
            return Err("Properties changes require a single file or folder.".into());
        };
        let item = window
            .facts
            .item
            .as_ref()
            .ok_or("Wait for the item's properties to load.")?;
        if !matches!(change, Change::Linux) && item.edit_target.is_none() {
            return Err(item.edit_target_error.clone().unwrap_or_else(|| {
                "Refresh Properties to retain the edit target before changing it.".into()
            }));
        }
        let action = match change {
            Change::Attr(flag, on)
                if item.linux.is_none() && matches!(flag, props::READONLY | props::HIDDEN) =>
            {
                Action::Attr(flag, on)
            }
            Change::Unblock if item.linux.is_none() => Action::Unblock,
            Change::Linux => {
                path.to_str().ok_or("This Linux path cannot be represented without data loss; no permission command was started.")?;
                let (distro, path) =
                    crate::wsl::linux_location(path).ok_or("This is not a WSL file or folder.")?;
                let edit = window
                    .linux
                    .as_ref()
                    .ok_or("Refresh the Linux details before changing them.")?;
                let owner = (edit.user != edit.base.user || edit.group != edit.base.group)
                    .then(|| (edit.user.trim().to_owned(), edit.group.trim().to_owned()));
                if let Some((user, group)) = &owner
                    && (!crate::wsl::valid_account(user) || !crate::wsl::valid_account(group))
                {
                    return Err("Owner and group must be Linux names or numbers.".into());
                }
                let mode = (edit.mode != edit.base.mode).then_some(edit.mode);
                if mode.is_none() && owner.is_none() {
                    return Err("No Linux permissions or owner changes were selected.".into());
                }
                Action::Linux {
                    distro,
                    path,
                    reviewed: Box::new(edit.base.clone()),
                    mode,
                    owner,
                    recursive: edit.recursive,
                    as_root: edit.as_root,
                }
            }
            _ => {
                return Err(
                    "This Properties change is not available for the selected item.".into(),
                );
            }
        };
        let request = Request {
            path: path.clone(),
            action,
            target: item.edit_target.clone(),
        };
        let origin = request.path.clone();
        let task = tasks::spawn("properties-edit", wake, CancelToken::default(), move || {
            work(request)
        })
        .map_err(|error| error.to_string())?;
        self.editing = Some(Editing { path: origin, task });
        self.query.cancel();
        self.progress = None;
        if let Some(window) = &mut self.window {
            window.reading = false;
            window.message = None;
        }
        Ok(())
    }

    pub(super) fn poll_edit(&mut self, wake: &Wake) -> Option<Completion> {
        let outcome = self.editing.as_mut()?.task.try_outcome()?;
        let editing = self.editing.take()?;
        let confirmed = matches!(&outcome.result, Ok(Ok(())));
        let failed = !confirmed || outcome.exit_error.is_some();
        let mut message = match outcome.result {
            Ok(Ok(())) => format!("Properties changed for {}.", editing.path.display()),
            Ok(Err(error)) => format!("{}: {error}", editing.path.display()),
            Err(error) => format!(
                "{error} Changes to {} weren't confirmed; refresh and inspect the file or folder before retrying.",
                editing.path.display()
            ),
        };
        if let Some(error) = outcome.exit_error {
            if confirmed {
                message.push_str(&format!("\nThe change was applied, but {error}"));
            } else {
                message.push_str(&format!("\n{error}"));
            }
        }
        let mut changes = Changes::default();
        changes.include(&editing.path);
        let refresh = self
            .window
            .as_ref()
            .filter(|window| window.paths.iter().any(|path| changes.affects(path)))
            .map(|window| window.paths.clone());
        let related = refresh.is_some();
        let mut notice = failed || !related;
        if let Some(paths) = refresh {
            if confirmed && let Err(error) = self.open(paths, wake) {
                message.push_str(&format!(
                    "\nThe updated properties couldn't be read: {error}"
                ));
                notice = true;
            }
            if let Some(window) = &mut self.window
                && failed
            {
                window.message = Some(message.clone());
                window.edit_blocked = !confirmed;
            }
        }
        Some(Completion {
            changes,
            path: editing.path,
            notice: notice.then_some(message),
            failed,
        })
    }
}
