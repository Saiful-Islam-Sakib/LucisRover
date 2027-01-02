use super::{
    state::*,
    view::{self, Act, EditAction},
};
use crate::{
    session::NetPlace,
    shellmenu::{Request, Target},
    win::DriveKind,
};
use egui::Ui;
use lucis_rover_core::path::{self as mpath, display_path};
use std::time::Duration;

const RESCAN_AFTER: Duration = Duration::from_secs(5);
const AUTO_SCANS: u32 = 3;

use super::connections::ConnectionRequest;
use crate::{
    app::App,
    network::{self, NetError},
    ui::repaint::wake,
};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
        if let Some(reason) = self.mutation_reason(crate::app::Mutation::Network) {
            return Err(reason.into());
        }
        self.features.network.start_connection(
            request,
            network::DialogParent::new(crate::keyhook::current_window()),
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
        remote: PathBuf,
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

    pub(crate) fn disconnect_drive(&mut self, letter: char) {
        let remote = self
            .features
            .storage
            .snap
            .as_ref()
            .and_then(|snapshot| snapshot.mapping(letter))
            .filter(|mapping| matches!(mapping.kind, lucis_rover_storage::MappingKind::Network))
            .filter(|mapping| !mapping.target.as_os_str().is_empty())
            .map(|mapping| mapping.target.clone());
        let Some(remote) = remote else {
            if let Some(reason) = self.mutation_reason(crate::app::Mutation::Network) {
                self.notify(reason);
            } else {
                self.notify(
                    "The network target isn't available yet. Refresh drives before disconnecting.",
                );
                self.rescan_devices();
            }
            return;
        };
        if let Err(error) = self.start_network_request(ConnectionRequest::Disconnect {
            letter,
            remote,
            force: false,
        }) {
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
        let mapping_request = !matches!(&update.request, ConnectionRequest::SignIn { .. });
        if let Some(result) = update.result {
            self.connection_finished(update.request, result, &mut update.notices);
        } else {
            self.features.network.force = None;
            self.load_places();
        }
        if mapping_request && !self.features.ops.quitting && !self.features.ops.confirm_quit {
            self.rescan_devices();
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
                notices.push(format!(
                    "{letter}: is now connected to {}",
                    display_path(&remote)
                ));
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
            (ConnectionRequest::Disconnect { letter, remote, .. }, Err(error))
                if network::files_open(&error) =>
            {
                self.features.network.force = Some((letter, remote, error.message));
            }
            (request, Err(error)) => {
                self.features.network.force = None;
                notices.push(request.failure(&error.message));
            }
        }
    }
}

impl App {
    /// Count and unit for the title row and status bar of an app page.
    pub(crate) fn page_count(&self, p: &Path) -> (usize, &'static str) {
        if mpath::is_recycle_bin(p) {
            (self.features.recycle_bin.items.len(), "item")
        } else if mpath::is_network(p) {
            let n = self.features.network.computers.as_ref().map_or(0, Vec::len);
            (n, "computer")
        } else if let Some(server) = mpath::server_of(p) {
            let n = match self.features.network.servers.get(&server.to_lowercase()) {
                Some(ServerState::Ready(shares, _)) => shares
                    .iter()
                    .filter(|s| self.preferences.settings.show_hidden || !s.hidden)
                    .count(),
                _ => 0,
            };
            (n, "shared folder")
        } else {
            (self.this_pc_count(), "drive")
        }
    }

    /// F5 on an app page.
    pub(crate) fn refresh_page(&mut self, p: &Path) {
        if mpath::is_recycle_bin(p) {
            self.refresh_recycle_bin();
        } else if mpath::is_network(p) {
            self.features.network.scans = 0;
            self.scan_network();
            self.load_places();
        } else if let Some(server) = mpath::server_of(p) {
            self.load_shares(server.to_owned());
        } else {
            self.load_places();
        }
    }

    /// `ftp://` addresses open in Windows Explorer, since they aren't folders Windows can list.
    pub(crate) fn open_outside(&mut self, path: &Path) -> bool {
        if !mpath::is_ftp(path) {
            return false;
        }
        self.launch_external(vec![crate::services::external_launch::Request::Explorer(
            path.to_path_buf(),
        )]);
        true
    }

    pub(crate) fn open_map_dialog(&mut self, folder: Option<PathBuf>) {
        if self.features.network.connections_running() {
            self.notify(
                "Wait for the current network request before opening another connection dialog.",
            );
            return;
        }
        let letters = network::free_letters();
        let Some(&letter) = letters.first() else {
            self.notify("Every drive letter is already in use.");
            return;
        };
        self.features.network.map = Some(MapDialog {
            letter,
            letters,
            folder: folder.unwrap_or_default().into(),
            reconnect: true,
            other_credentials: false,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn open_place_dialog(&mut self, edit: Option<usize>) {
        let (name, address) = edit
            .and_then(|i| self.features.network_places.get(i))
            .map(|p| (p.name.clone(), p.address.clone().into()))
            .unwrap_or_default();
        self.features.network.place = Some(PlaceDialog {
            edit,
            name,
            address,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn remove_place(&mut self, i: usize) {
        if i < self.features.network_places.len() {
            let p = self.features.network_places.remove(i);
            self.notify(format!("Removed \"{}\" from network locations.", p.name));
        }
    }

    fn save_place(&mut self, address: PathBuf) {
        if !valid_place(&address) {
            self.notify("That selected location isn't a valid network address.");
            return;
        }
        if self
            .features
            .network_places
            .iter()
            .any(|p| p.address == address)
        {
            self.notify("That location is already saved.");
            return;
        }
        let name = default_place_name(&display_path(&address));
        self.notify(format!("Saved \"{name}\" to network locations."));
        self.features
            .network_places
            .push(NetPlace { name, address });
    }

    fn mapped_drives(&self) -> Vec<(char, PathBuf, String)> {
        let Some(places) = self.services.places.snapshot() else {
            return Vec::new();
        };
        places
            .drives
            .iter()
            .filter_map(|d| {
                let look = self.drive_look(d.letter, d.kind);
                (look.network.is_some() || d.kind == DriveKind::Network).then(|| {
                    (
                        d.letter,
                        d.root.clone(),
                        look.network.unwrap_or_else(|| d.title()),
                    )
                })
            })
            .collect()
    }

    // ---- pages ------------------------------------------------------------------------

    pub(crate) fn network_page(&mut self, ui: &mut Ui, s: usize, t: &crate::theme::Theme) {
        let n = &self.features.network;
        let due = n
            .last_scan
            .is_some_and(|at| at.elapsed() >= RESCAN_AFTER && n.scans < AUTO_SCANS)
            && n.discovery_error.is_none();
        if !n.scanning && !n.reads_closing() && (n.computers.is_none() || due) {
            self.scan_network();
        } else if n.scans < AUTO_SCANS && n.discovery_error.is_none() {
            ui.ctx().request_repaint_after(RESCAN_AFTER);
        }

        let filter = self.pane(s).filter().to_lowercase();
        let mapped = self.mapped_drives();
        let act = view::page(
            ui,
            &self.features.network,
            t,
            view::PageEnv {
                filter,
                mapped,
                places: &self.features.network_places,
            },
        );
        self.page_act(s, act);
    }

    pub(crate) fn server_page(
        &mut self,
        ui: &mut Ui,
        s: usize,
        t: &crate::theme::Theme,
        server: &str,
    ) {
        let key = server.to_lowercase();
        if self.features.network.needs_shares(&key) && !self.features.network.reads_closing() {
            self.load_shares(server.to_owned());
        }

        let act = view::server(
            ui,
            &self.features.network,
            t,
            server,
            view::ServerEnv {
                filter: self.pane(s).filter().to_lowercase(),
                can_back: self.pane(s).history().can_go_back(),
                show_hidden: self.preferences.settings.show_hidden,
            },
        );
        self.page_act(s, act);
    }

    fn page_act(&mut self, s: usize, act: Option<Act>) {
        match act {
            Some(Act::Open(p)) => self.navigate(s, p),
            Some(Act::NewTab(p)) => self.open_tab(s, p, true),
            Some(Act::OtherSide(p)) => {
                self.navigation.split = true;
                self.navigate(1 - s, p);
            }
            Some(Act::Map(folder)) => self.open_map_dialog(folder),
            Some(Act::Disconnect(l)) => self.disconnect_drive(l),
            Some(Act::AddPlace) => self.open_place_dialog(None),
            Some(Act::SavePlace(a)) => self.save_place(a),
            Some(Act::EditPlace(i)) => self.open_place_dialog(Some(i)),
            Some(Act::RemovePlace(i)) => self.remove_place(i),
            Some(Act::SignIn(p)) => self.sign_in(p),
            Some(Act::Retry(server)) => self.load_shares(server),
            Some(Act::Back) => self.pane_mut(s).back(1),
            Some(Act::Properties(p)) => self.send_shell(Request::Verb {
                target: Target::Items(vec![p]),
                verb: "properties",
            }),
            Some(Act::CopyPath(p)) => {
                self.ctx.copy_text(display_path(&p));
                self.notify("Path copied.");
            }
            Some(Act::SharingSettings) => {
                self.launch_external(vec![
                    crate::services::external_launch::Request::SharingSettings,
                ]);
            }
            Some(Act::Cmd(c)) => {
                self.navigation.active = s;
                self.run(c);
            }
            None => {}
        }
    }

    // ---- dialogs ----------------------------------------------------------------------

    pub(crate) fn network_dialogs(&mut self, ctx: &egui::Context) {
        if self.features.network.force.is_some() {
            self.force_dialog(ctx);
        } else if self.features.network.map.is_some() {
            self.map_dialog(ctx);
        } else if self.features.network.place.is_some() {
            self.place_dialog(ctx);
        } else if self.features.network.disconnect_open {
            self.disconnect_dialog(ctx);
        }
    }

    fn map_dialog(&mut self, ctx: &egui::Context) {
        let busy = self.features.network.connection_label();
        let connection_error = self.features.network.connection_error().map(str::to_owned);
        let Some(d) = &mut self.features.network.map else {
            return;
        };
        match view::map_dialog(ctx, d, busy, connection_error) {
            Some(EditAction::Close) => {
                self.features.network.map = None;
                return;
            }
            Some(EditAction::Submit) => {}
            None => return,
        }
        let Some(remote) = d.remote() else {
            d.error = Some(r"Enter a shared folder such as \\server\share.".into());
            return;
        };
        d.error = None;
        let (letter, reconnect, other) = (d.letter, d.reconnect, d.other_credentials);
        self.map_network_drive(letter, remote, reconnect, other);
    }

    fn place_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = &mut self.features.network.place else {
            return;
        };
        match view::place_dialog(ctx, d) {
            Some(EditAction::Close) => {
                self.features.network.place = None;
                return;
            }
            Some(EditAction::Submit) => {}
            None => return,
        }
        let address = d.address.value().into_owned();
        if !valid_place(&address) {
            d.error = Some(
                r"Enter a shared folder (\\server\share), a WebDAV address (https://…) or an FTP site (ftp://…)."
                    .into(),
            );
            return;
        }
        let name = match d.name.trim() {
            "" => default_place_name(&display_path(&address)),
            n => n.to_owned(),
        };
        let place = NetPlace { name, address };
        match d.edit {
            Some(i) if i < self.features.network_places.len() => {
                self.features.network_places[i] = place
            }
            _ => self.features.network_places.push(place),
        }
        self.features.network.place = None;
    }

    fn disconnect_dialog(&mut self, ctx: &egui::Context) {
        let mapped = self.mapped_drives();
        let busy = self.features.network.connection_label();
        let view::DisconnectOutcome { pick, close } =
            view::disconnect_dialog(ctx, mapped, busy, self.features.network.connection_error());
        if let Some(l) = pick {
            self.disconnect_drive(l);
        }
        if close {
            self.features.network.disconnect_open = false;
        }
    }

    fn force_dialog(&mut self, ctx: &egui::Context) {
        let Some((letter, remote, msg)) = self.features.network.force.clone() else {
            return;
        };

        let choice = view::force_dialog(ctx, letter, &remote, msg);
        match choice {
            Some(true) => {
                self.features.network.force = None;
                if let Err(error) = self.start_network_request(ConnectionRequest::Disconnect {
                    letter,
                    remote,
                    force: true,
                }) {
                    self.notify(error);
                }
            }
            Some(false) => self.features.network.force = None,
            None => {}
        }
    }
}
