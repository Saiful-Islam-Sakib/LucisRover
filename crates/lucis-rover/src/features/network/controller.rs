use super::connections::ConnectionRequest;
use crate::{
    app::App,
    network::{self, NetError},
    ui::repaint::wake,
};
use std::collections::HashSet;
use std::path::PathBuf;

impl App {
    fn visible_network_servers(&self) -> HashSet<String> {
        self.visible_sides()
            .filter_map(|side| self.pane(side).current())
            .filter_map(lucis_rover_core::path::server_of)
            .map(str::to_lowercase)
            .collect()
    }

    pub(super) fn load_shares(&mut self, server: String) {
        let targets = self.visible_network_servers();
        self.features.network.keep_share_targets(&targets);
        if !targets.contains(&server.to_lowercase()) {
            self.features.network.invalidate_server(&server);
            return;
        }
        if let Err(error) = self.features.network.load_shares(server, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn scan_network(&mut self) {
        if let Err(error) = self.features.network.scan(&wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn poll_network_reads(&mut self) -> Vec<String> {
        let targets = self.visible_network_servers();
        self.features.network.keep_share_targets(&targets);
        self.features.network.poll_reads()
    }

    pub(crate) fn resume_network_reads(&mut self) {
        let (discovery, servers) = self.features.network.resume_reads();
        if discovery {
            self.scan_network();
        }
        for server in servers {
            self.load_shares(server);
        }
    }

    fn start_network_request(&mut self, request: ConnectionRequest) -> Result<(), String> {
        if let Some(reason) = self.features.ops.mutation_block_reason() {
            return Err(reason.into());
        }
        if self.features.ops.busy()
            || self.features.props.is_editing()
            || self.file_diff_saving()
            || self.features.storage.actions_running()
            || self.features.archive.opening()
            || self.features.plugins.actions_running()
            || self.services.components.installing()
            || self.features.cloud.configuration_running()
        {
            return Err("Wait for file operations, Properties changes, saves, storage/cloud requests, archive opens, plugin actions and component installations before changing a network connection.".into());
        }
        self.features.network.start_connection(
            request,
            network::DialogParent::new(crate::keyhook::main_window()),
            &wake(&self.ctx),
        )
    }

    pub(crate) fn sign_in(&mut self, path: PathBuf) {
        let Some(remote) = network::connection_root(&path) else {
            self.notify("Select a valid network computer or shared folder before signing in.");
            return;
        };
        if let Err(error) = self.start_network_request(ConnectionRequest::SignIn { path, remote }) {
            self.notify(error);
        }
    }

    pub(super) fn map_network_drive(
        &mut self,
        letter: char,
        remote: String,
        reconnect: bool,
        other_credentials: bool,
    ) {
        let request = ConnectionRequest::Map {
            letter,
            remote,
            reconnect,
            other_credentials,
        };
        if let Err(error) = self.start_network_request(request) {
            if let Some(dialog) = &mut self.features.network.map {
                dialog.error = Some(error);
            } else {
                self.notify(error);
            }
        }
    }

    pub(crate) fn disconnect_drive(&mut self, letter: char, force: bool) {
        if let Err(error) =
            self.start_network_request(ConnectionRequest::Disconnect { letter, force })
        {
            self.notify(error);
        } else if let Some(label) = self.features.network.connection_label() {
            self.notify(label);
        }
    }

    pub(crate) fn poll_network_connections(&mut self) -> Vec<String> {
        let Some(mut update) = self.features.network.poll_connections() else {
            return Vec::new();
        };
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a network request failed. Inspect its outcome before retrying or closing.".into()
            );
        }
        if let Some(result) = update.result {
            self.connection_finished(update.request, result, &mut update.notices);
        } else {
            self.features.network.force = None;
            self.load_places();
        }
        update.notices
    }

    fn connection_finished(
        &mut self,
        request: ConnectionRequest,
        result: Result<(), NetError>,
        notices: &mut Vec<String>,
    ) {
        if result.as_ref().is_err_and(NetError::cancelled) {
            return;
        }
        match (request, result) {
            (ConnectionRequest::SignIn { path, .. }, Ok(())) => {
                if let Some(server) = lucis_rover_core::path::server_of(&path) {
                    self.features.network.invalidate_server(server);
                    if !self.features.ops.quitting && !self.features.ops.confirm_quit {
                        self.load_shares(server.to_owned());
                    }
                }
                for side in &mut self.navigation.sides {
                    for tab in side.tabs.iter_mut() {
                        if tab.pane.current() == Some(path.as_path()) {
                            tab.pane.refresh();
                        }
                    }
                }
            }
            (ConnectionRequest::Map { letter, remote, .. }, Ok(())) => {
                self.features.network.map = None;
                notices.push(format!("{letter}: is now connected to {remote}"));
                self.load_places();
                if !self.features.ops.quitting && !self.features.ops.confirm_quit {
                    self.navigate(
                        self.navigation.active,
                        PathBuf::from(format!("{letter}:\\")),
                    );
                }
            }
            (ConnectionRequest::Disconnect { letter, .. }, Ok(())) => {
                self.features.network.force = None;
                notices.push(format!("Disconnected {letter}:"));
                self.load_places();
            }
            (ConnectionRequest::Map { .. }, Err(error)) if self.features.network.map.is_some() => {
                let message = self
                    .features
                    .network
                    .connection_error()
                    .unwrap_or(&error.message)
                    .to_owned();
                if let Some(dialog) = &mut self.features.network.map {
                    dialog.error = Some(message);
                }
            }
            (ConnectionRequest::Disconnect { letter, .. }, Err(error))
                if network::files_open(&error) =>
            {
                self.features.network.force = Some((letter, error.message));
            }
            (request, Err(error)) => {
                self.features.network.force = None;
                notices.push(request.failure(&error.message));
            }
        }
    }
}
