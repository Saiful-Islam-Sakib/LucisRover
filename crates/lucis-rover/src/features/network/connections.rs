use super::state::NetworkState;
use crate::{
    network::{self, DialogParent, NetError},
    services::tasks::{self, CancelToken, Task, TaskError, Wake},
};
use lucis_rover_core::path::display_path;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum ConnectionRequest {
    SignIn {
        path: PathBuf,
        remote: PathBuf,
    },
    Map {
        letter: char,
        remote: PathBuf,
        reconnect: bool,
        other_credentials: bool,
    },
    Disconnect {
        letter: char,
        remote: PathBuf,
        force: bool,
    },
}

impl ConnectionRequest {
    fn name(&self) -> &'static str {
        match self {
            Self::SignIn { .. } => "network-sign-in",
            Self::Map { .. } => "network-map-drive",
            Self::Disconnect { .. } => "network-disconnect",
        }
    }

    fn label(&self) -> String {
        match self {
            Self::SignIn { path, .. } => format!("Signing in to {}\u{2026}", display_path(path)),
            Self::Map { letter, remote, .. } => {
                format!("Connecting {letter}: to {}\u{2026}", display_path(remote))
            }
            Self::Disconnect { letter, .. } => format!("Disconnecting {letter}:\u{2026}"),
        }
    }

    pub(super) fn failure(&self, error: &str) -> String {
        match self {
            Self::SignIn { .. } => format!("Couldn't sign in: {error}"),
            Self::Map { letter, .. } => format!("Couldn't connect {letter}: {error}"),
            Self::Disconnect { letter, .. } => format!("Couldn't disconnect {letter}: {error}"),
        }
    }

    fn perform(&self, parent: DialogParent) -> Result<(), NetError> {
        match self {
            Self::SignIn { remote, .. } => network::sign_in(parent, remote),
            Self::Map {
                letter,
                remote,
                reconnect,
                other_credentials,
            } => network::map_drive(parent, *letter, remote, *reconnect, *other_credentials),
            Self::Disconnect {
                letter,
                remote,
                force,
            } => network::disconnect(*letter, remote, *force),
        }
    }
}

struct Pending {
    request: ConnectionRequest,
    task: Task<Result<(), NetError>>,
}

#[derive(Default)]
pub(super) struct Connections {
    pending: Option<Pending>,
    closing: bool,
    error: Option<String>,
}

pub(super) struct ConnectionUpdate {
    pub(super) request: ConnectionRequest,
    pub(super) result: Option<Result<(), NetError>>,
    pub(super) notices: Vec<String>,
    pub(super) failed: bool,
}

impl NetworkState {
    pub(crate) fn connections_running(&self) -> bool {
        self.connections.pending.is_some()
    }

    pub(crate) fn block_connections(&mut self) {
        self.connections.closing = true;
    }

    pub(crate) fn resume_connections(&mut self) {
        self.connections.closing = false;
    }

    pub(super) fn connection_label(&self) -> Option<String> {
        self.connections
            .pending
            .as_ref()
            .map(|pending| pending.request.label())
    }

    pub(super) fn connection_error(&self) -> Option<&str> {
        self.connections.error.as_deref()
    }

    pub(super) fn start_connection(
        &mut self,
        request: ConnectionRequest,
        parent: DialogParent,
        wake: &Wake,
    ) -> Result<(), String> {
        let wake = wake.clone();
        self.start_connection_using(request, move |request| {
            let request = request.clone();
            tasks::spawn(request.name(), &wake, CancelToken::default(), move || {
                request.perform(parent)
            })
        })
    }

    fn start_connection_using(
        &mut self,
        request: ConnectionRequest,
        spawn: impl FnOnce(&ConnectionRequest) -> Result<Task<Result<(), NetError>>, TaskError>,
    ) -> Result<(), String> {
        if self.connections.closing {
            return Err("Choose Keep running before changing another network connection.".into());
        }
        if self.connections_running() {
            return Err(
                "Wait for the current network request to finish before starting another.".into(),
            );
        }
        let task = match spawn(&request) {
            Ok(task) => task,
            Err(error) => {
                let message = request.failure(&error.to_string());
                self.connections.error = Some(message.clone());
                return Err(message);
            }
        };
        self.connections.pending = Some(Pending { request, task });
        self.connections.error = None;
        Ok(())
    }

    pub(super) fn poll_connections(&mut self) -> Option<ConnectionUpdate> {
        let outcome = self.connections.pending.as_mut()?.task.try_outcome()?;
        let pending = self.connections.pending.take()?;
        let mut notices = Vec::new();
        let result = match outcome.result {
            Ok(result) => Some(result),
            Err(error) => {
                notices.push(format!(
                    "{}\nThe network connection may have changed without a confirmed result. Check Windows/current connections before retrying; the request will not be replayed automatically.",
                    pending.request.failure(&error.to_string())
                ));
                None
            }
        };
        notices.extend(outcome.exit_error.map(|error| error.to_string()));
        let domain_error = result
            .as_ref()
            .and_then(|result| result.as_ref().err())
            .filter(|error| !error.cancelled())
            .map(|error| pending.request.failure(&error.message));
        let errors: Vec<_> = domain_error
            .into_iter()
            .chain(notices.iter().cloned())
            .collect();
        let failed = !errors.is_empty();
        self.connections.error = failed.then(|| errors.join("\n"));
        Some(ConnectionUpdate {
            request: pending.request,
            result,
            notices,
            failed,
        })
    }
}

#[cfg(test)]
mod tests;
