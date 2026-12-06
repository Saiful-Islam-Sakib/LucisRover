//! The Network page (computers found on the local network, mapped drives and saved network
//! locations), a computer's page listing its shared folders (`\\server`), signing in to protected
//! shares, and the Map network drive / Disconnect / network location dialogs.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{
    self, Button, Color32, FontId, Id, Key, Margin, Modal, RichText, ScrollArea, Sense, TextEdit,
    Ui, Vec2,
};
use lucis_rover_core::path::{self as mpath, display_path};

use crate::{
    app::{App, Msg},
    commands::Cmd,
    fonts,
    network::{self, Computer, NetError, Share},
    session::NetPlace,
    shellmenu::{Request, Target},
    theme::{self, Theme, glyph},
    thispc::{self, Card},
    win::DriveKind,
};

/// Discovery fills in over a few seconds, so the page looks again a couple of times.
const RESCAN_AFTER: Duration = Duration::from_secs(5);
const AUTO_SCANS: u32 = 3;

pub(crate) enum NetMsg {
    Found(Computer),
    Computers(Vec<Computer>),
    Shares(String, Result<Vec<Share>, NetError>),
    SignedIn(PathBuf, Result<(), NetError>),
    Mapped(char, String, Result<(), NetError>),
    Disconnected(char, Result<(), NetError>),
}

enum ServerState {
    Loading,
    Ready(Vec<Share>),
    Failed(NetError),
}

#[derive(Default)]
pub(crate) struct NetworkState {
    pub(crate) computers: Option<Vec<Computer>>,
    scanning: bool,
    scans: u32,
    last_scan: Option<Instant>,
    servers: HashMap<String, ServerState>,
    map: Option<MapDialog>,
    place: Option<PlaceDialog>,
    pub(crate) disconnect_open: bool,
    force: Option<(char, String)>,
    /// What's waiting on Windows (a sign-in or connection), shown with a spinner.
    busy: Option<String>,
}

impl NetworkState {
    pub(crate) fn modal_open(&self) -> bool {
        self.map.is_some() || self.place.is_some() || self.disconnect_open || self.force.is_some()
    }
}

struct MapDialog {
    letter: char,
    letters: Vec<char>,
    folder: String,
    reconnect: bool,
    other_credentials: bool,
    error: Option<String>,
    focus: bool,
}

struct PlaceDialog {
    edit: Option<usize>,
    name: String,
    address: String,
    error: Option<String>,
    focus: bool,
}

enum Act {
    Open(PathBuf),
    NewTab(PathBuf),
    OtherSide(PathBuf),
    Map(Option<String>),
    Disconnect(char),
    AddPlace,
    SavePlace(String),
    EditPlace(usize),
    RemovePlace(usize),
    SignIn(PathBuf),
    Retry(String),
    Back,
    Properties(PathBuf),
    CopyPath(PathBuf),
    SharingSettings,
    Cmd(Cmd),
}

/// The tab and address-bar glyph for the app's own pages.
pub(crate) fn page_glyph(p: &Path) -> Option<char> {
    if mpath::is_this_pc(p) {
        Some(glyph::PC)
    } else if mpath::is_network(p) {
        Some(glyph::NETWORK)
    } else if mpath::server_of(p).is_some() {
        Some(glyph::SERVER)
    } else {
        None
    }
}

/// The address a saved location opens: a share or WebDAV folder, or an `ftp://` URL.
pub(crate) fn place_path(place: &NetPlace) -> Option<PathBuf> {
    mpath::resolve_input(&place.address, None).ok()
}

pub(crate) fn place_glyph(place: &NetPlace) -> char {
    let a = place.address.trim().to_ascii_lowercase();
    if a.starts_with("http") || a.starts_with("ftp") {
        glyph::GLOBE
    } else {
        glyph::NETWORK
    }
}

/// A name for a new location: the last folder of the address, or its host.
fn default_place_name(address: &str) -> String {
    let a = address.trim().trim_matches('"');
    let a = a
        .split_once("://")
        .map_or(a, |(_, rest)| rest)
        .trim_start_matches(['\\', '/']);
    a.rsplit(['\\', '/'])
        .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case("DavWWWRoot"))
        .unwrap_or(a)
        .to_owned()
}

fn valid_place(address: &str) -> bool {
    network::remote_from_input(address).is_some() || mpath::is_ftp(Path::new(address.trim()))
}

fn section(ui: &mut Ui, title: &str, t: &Theme, extra: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(title)
                .font(FontId::new(t.font, fonts::semibold()))
                .color(t.muted),
        );
        extra(ui);
    });
    ui.add_space(6.0);
}

fn cards(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(thispc::GAP);
        f(ui);
    });
    ui.add_space(18.0);
}

fn open_menu(ui: &mut Ui, p: &Path, act: &mut Option<Act>) {
    ui.set_min_width(210.0);
    if ui.button("Open").clicked() {
        *act = Some(Act::Open(p.to_path_buf()));
    }
    if ui.button("Open in new tab").clicked() {
        *act = Some(Act::NewTab(p.to_path_buf()));
    }
    if ui.button("Open in other pane").clicked() {
        *act = Some(Act::OtherSide(p.to_path_buf()));
    }
}

fn clicks(resp: &egui::Response, p: &Path, act: &mut Option<Act>) {
    if resp.middle_clicked() {
        *act = Some(Act::NewTab(p.to_path_buf()));
    } else if resp.clicked() {
        *act = Some(Act::Open(p.to_path_buf()));
    }
}

fn tile(path: PathBuf, g: char, title: String, tip: String) -> Card {
    Card {
        path,
        glyph: g,
        shell_icon: false,
        title,
        line: None,
        used: None,
        tip,
        eject: None,
        drive: false,
    }
}

impl App {
    /// Count and unit for the title row and status bar of an app page.
    pub(crate) fn page_count(&self, p: &Path) -> (usize, &'static str) {
        if mpath::is_network(p) {
            let n = self.network.computers.as_ref().map_or(0, Vec::len);
            (n, "computer")
        } else if let Some(server) = mpath::server_of(p) {
            let n = match self.network.servers.get(&server.to_lowercase()) {
                Some(ServerState::Ready(shares)) => shares
                    .iter()
                    .filter(|s| self.settings.show_hidden || !s.hidden)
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
        if mpath::is_network(p) {
            self.network.scans = 0;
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
        match std::process::Command::new("explorer.exe").arg(path).spawn() {
            Ok(_) => self.notify("FTP sites open in Windows Explorer."),
            Err(e) => self.notify(format!("Couldn't open {}: {e}", path.display())),
        }
        true
    }

    pub(crate) fn scan_network(&mut self) {
        if self.network.scanning {
            return;
        }
        self.network.scanning = true;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let found = network::discover(|c| {
                if tx.send(Msg::Network(NetMsg::Found(c.clone()))).is_ok() {
                    ctx.request_repaint();
                }
            });
            if tx.send(Msg::Network(NetMsg::Computers(found))).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn load_shares(&mut self, server: String) {
        self.network
            .servers
            .insert(server.to_lowercase(), ServerState::Loading);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let r = network::shares(&server);
            if tx.send(Msg::Network(NetMsg::Shares(server, r))).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    /// Asks Windows for a user name and password for the share (or computer) holding `path`.
    pub(crate) fn sign_in(&mut self, path: PathBuf) {
        let Some(root) = network::connection_root(&path) else {
            return;
        };
        if self.network.busy.is_some() {
            return;
        }
        self.network.busy = Some(format!("Signing in to {}…", display_path(&path)));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let owner = crate::keyhook::main_window();
        let owner = owner.0 as isize;
        thread::spawn(move || {
            let owner = windows::Win32::Foundation::HWND(owner as *mut _);
            let r = network::sign_in(owner, &root);
            if tx.send(Msg::Network(NetMsg::SignedIn(path, r))).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn open_map_dialog(&mut self, folder: Option<String>) {
        let letters = network::free_letters();
        let Some(&letter) = letters.first() else {
            self.notify("Every drive letter is already in use.");
            return;
        };
        self.network.map = Some(MapDialog {
            letter,
            letters,
            folder: folder.unwrap_or_default(),
            reconnect: true,
            other_credentials: false,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn open_place_dialog(&mut self, edit: Option<usize>) {
        let (name, address) = edit
            .and_then(|i| self.network_places.get(i))
            .map(|p| (p.name.clone(), p.address.clone()))
            .unwrap_or_default();
        self.network.place = Some(PlaceDialog {
            edit,
            name,
            address,
            error: None,
            focus: true,
        });
    }

    pub(crate) fn disconnect_drive(&mut self, letter: char, force: bool) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let r = network::disconnect(letter, force);
            if tx
                .send(Msg::Network(NetMsg::Disconnected(letter, r)))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn remove_place(&mut self, i: usize) {
        if i < self.network_places.len() {
            let p = self.network_places.remove(i);
            self.notify(format!("Removed \"{}\" from network locations.", p.name));
        }
    }

    fn save_place(&mut self, address: String) {
        if self.network_places.iter().any(|p| p.address == address) {
            self.notify("That location is already saved.");
            return;
        }
        let name = default_place_name(&address);
        self.notify(format!("Saved \"{name}\" to network locations."));
        self.network_places.push(NetPlace { name, address });
    }

    pub(crate) fn network_msg(&mut self, msg: NetMsg) {
        match msg {
            NetMsg::Found(c) => {
                let all = self.network.computers.get_or_insert_with(Vec::new);
                if !all.iter().any(|o| o.name.eq_ignore_ascii_case(&c.name)) {
                    all.push(c);
                    all.sort_by_key(|c| c.name.to_lowercase());
                }
            }
            NetMsg::Computers(found) => {
                let n = &mut self.network;
                n.scanning = false;
                n.scans += 1;
                n.last_scan = Some(Instant::now());
                // Later scans can briefly miss machines; keep what earlier ones saw.
                let mut all = n.computers.take().unwrap_or_default();
                for c in found {
                    if !all.iter().any(|o| o.name.eq_ignore_ascii_case(&c.name)) {
                        all.push(c);
                    }
                }
                all.sort_by_key(|c| c.name.to_lowercase());
                n.computers = Some(all);
            }
            NetMsg::Shares(server, r) => {
                let state = match r {
                    Ok(s) => ServerState::Ready(s),
                    Err(e) => ServerState::Failed(e),
                };
                self.network.servers.insert(server.to_lowercase(), state);
            }
            NetMsg::SignedIn(path, r) => {
                self.network.busy = None;
                match r {
                    Ok(()) => {
                        if let Some(server) = mpath::server_of(&path) {
                            self.load_shares(server.to_owned());
                        }
                        for side in &mut self.sides {
                            for tab in side.tabs.iter_mut() {
                                if tab.pane.current() == Some(path.as_path()) {
                                    tab.pane.refresh();
                                }
                            }
                        }
                    }
                    Err(e) if e.cancelled() => {}
                    Err(e) => self.notify(format!("Couldn't sign in: {}", e.message)),
                }
            }
            NetMsg::Mapped(letter, remote, r) => {
                self.network.busy = None;
                match r {
                    Ok(()) => {
                        self.network.map = None;
                        self.notify(format!("{letter}: is now connected to {remote}"));
                        self.load_places();
                        let s = self.active;
                        self.navigate(s, PathBuf::from(format!("{letter}:\\")));
                    }
                    Err(e) if e.cancelled() => {}
                    Err(e) => {
                        if let Some(d) = &mut self.network.map {
                            d.error = Some(e.message);
                        } else {
                            self.notify(e.message);
                        }
                    }
                }
            }
            NetMsg::Disconnected(letter, r) => match r {
                Ok(()) => {
                    self.network.force = None;
                    self.notify(format!("Disconnected {letter}:"));
                    self.load_places();
                }
                Err(e) if network::files_open(&e) => {
                    self.network.force = Some((letter, e.message));
                }
                Err(e) => {
                    self.network.force = None;
                    self.notify(format!("Couldn't disconnect {letter}: {}", e.message));
                }
            },
        }
    }

    fn mapped_drives(&self) -> Vec<(char, PathBuf, String)> {
        let Some(places) = &self.places else {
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

    pub(crate) fn network_page(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        let n = &self.network;
        let due = n
            .last_scan
            .is_some_and(|at| at.elapsed() >= RESCAN_AFTER && n.scans < AUTO_SCANS);
        if !n.scanning && (n.computers.is_none() || due) {
            self.scan_network();
        } else if n.scans < AUTO_SCANS {
            ui.ctx().request_repaint_after(RESCAN_AFTER);
        }
        let filter = self.pane(s).filter().to_lowercase();
        let keep = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
        let mut act = None;
        background_menu(ui, &mut act);

        let computers: Vec<Computer> = self
            .network
            .computers
            .iter()
            .flatten()
            .filter(|c| keep(&c.name))
            .cloned()
            .collect();
        let mapped: Vec<_> = self
            .mapped_drives()
            .into_iter()
            .filter(|(l, _, target)| keep(target) || keep(&format!("{l}:")))
            .collect();
        let places: Vec<(usize, NetPlace)> = self
            .network_places
            .iter()
            .cloned()
            .enumerate()
            .filter(|(_, p)| keep(&p.name))
            .collect();
        let scanning = self.network.scanning;
        let first_scan = scanning && self.network.scans == 0;

        page_scroll(ui, |ui| {
            ui.horizontal(|ui| {
                if theme::command_button(
                    ui,
                    Some(glyph::MAP_DRIVE),
                    "Map network drive",
                    false,
                    false,
                    true,
                )
                .clicked()
                {
                    act = Some(Act::Map(None));
                }
                if theme::command_button(
                    ui,
                    Some(glyph::GLOBE),
                    "Add network location",
                    false,
                    false,
                    true,
                )
                .clicked()
                {
                    act = Some(Act::AddPlace);
                }
                theme::vsep(ui);
                if theme::command_button(
                    ui,
                    Some(glyph::SETTINGS),
                    "Sharing settings",
                    false,
                    false,
                    true,
                )
                .on_hover_text("Network discovery and file sharing (Windows Settings)")
                .clicked()
                {
                    act = Some(Act::SharingSettings);
                }
            });
            ui.add_space(14.0);

            section(ui, "Computers", t, |ui| {
                if scanning {
                    ui.add(egui::Spinner::new().size(12.0).color(t.muted));
                }
            });
            if computers.is_empty() {
                let msg = if first_scan && filter.is_empty() {
                    "Looking for computers and devices on your network…".to_owned()
                } else if !filter.is_empty() {
                    format!("No computers match \"{filter}\"")
                } else {
                    "No computers found. Network discovery may be off, or the other computers \
                     may not share anything. You can still type \\\\computer-name in the \
                     address bar."
                        .to_owned()
                };
                ui.label(RichText::new(msg).color(t.muted));
                ui.add_space(18.0);
            } else {
                cards(ui, |ui| {
                    for c in &computers {
                        let card = tile(
                            c.path.clone(),
                            glyph::SERVER,
                            c.name.clone(),
                            display_path(&c.path),
                        );
                        let resp = thispc::draw_card(ui, &card, thispc::TILE, None, t);
                        clicks(&resp, &c.path, &mut act);
                        resp.context_menu(|ui| {
                            open_menu(ui, &c.path, &mut act);
                            ui.separator();
                            if ui.button(theme::mi("Map network drive…")).clicked() {
                                act = Some(Act::Map(Some(format!("{}\\", display_path(&c.path)))));
                            }
                            if ui.button(theme::mi("Sign in…")).clicked() {
                                act = Some(Act::SignIn(c.path.clone()));
                            }
                            if ui.button(theme::mi("Copy path")).clicked() {
                                act = Some(Act::CopyPath(c.path.clone()));
                            }
                        });
                    }
                });
            }

            if !mapped.is_empty() {
                section(ui, "Mapped drives", t, |_| {});
                cards(ui, |ui| {
                    for (letter, root, target) in &mapped {
                        let card = Card {
                            path: root.clone(),
                            glyph: glyph::NETWORK,
                            shell_icon: false,
                            title: format!("{letter}:"),
                            line: Some(target.clone()),
                            used: None,
                            tip: format!("Network drive → {target}"),
                            eject: None,
                            drive: true,
                        };
                        let resp = thispc::draw_card(ui, &card, thispc::DRIVE, None, t);
                        clicks(&resp, root, &mut act);
                        resp.context_menu(|ui| {
                            open_menu(ui, root, &mut act);
                            ui.separator();
                            if ui.button(theme::mi("Disconnect")).clicked() {
                                act = Some(Act::Disconnect(*letter));
                            }
                            if ui.button(theme::mi("Properties")).clicked() {
                                act = Some(Act::Properties(root.clone()));
                            }
                        });
                    }
                });
            }

            if !places.is_empty() {
                section(ui, "Saved locations", t, |_| {});
                cards(ui, |ui| {
                    for (i, place) in &places {
                        let Some(path) = place_path(place) else {
                            continue;
                        };
                        let card = tile(
                            path.clone(),
                            place_glyph(place),
                            place.name.clone(),
                            place.address.clone(),
                        );
                        let resp = thispc::draw_card(ui, &card, thispc::TILE, None, t);
                        clicks(&resp, &path, &mut act);
                        resp.context_menu(|ui| {
                            open_menu(ui, &path, &mut act);
                            ui.separator();
                            if ui.button(theme::mi("Edit…")).clicked() {
                                act = Some(Act::EditPlace(*i));
                            }
                            if ui.button(theme::mi("Remove")).clicked() {
                                act = Some(Act::RemovePlace(*i));
                            }
                        });
                    }
                });
            }

            ui.label(
                RichText::new(
                    "Tip: type \\\\computer-name in the address bar to see the folders it shares.",
                )
                .size(t.small())
                .color(t.faint),
            );
        });
        self.page_act(s, act);
    }

    pub(crate) fn server_page(&mut self, ui: &mut Ui, s: usize, t: &Theme, server: &str) {
        let key = server.to_lowercase();
        if !self.network.servers.contains_key(&key) {
            self.load_shares(server.to_owned());
        }
        let server_path = mpath::server_path(server);
        let mut act = None;
        let busy = self.network.busy.clone();
        let can_back = self.pane(s).history().can_go_back();
        match &self.network.servers[&key] {
            ServerState::Loading => {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.2);
                    ui.add(egui::Spinner::new().size(22.0).color(t.muted));
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(format!("Getting the folders {server} shares…"))
                            .color(t.muted),
                    );
                });
            }
            ServerState::Failed(e) => {
                let sign_in = e.needs_sign_in();
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.18);
                    ui.label(
                        RichText::new(
                            if sign_in {
                                glyph::SIGN_IN
                            } else {
                                glyph::WARNING
                            }
                            .to_string(),
                        )
                        .font(theme::icon_font(36.0))
                        .color(if sign_in { t.accent } else { t.warn }),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(if sign_in {
                            format!("Sign in to see what {server} shares")
                        } else {
                            format!("Couldn't get the folders {server} shares")
                        })
                        .font(FontId::new(17.0, fonts::semibold()))
                        .color(t.text),
                    );
                    ui.label(RichText::new(&e.message).color(t.muted));
                    ui.add_space(14.0);
                    action_row(ui, sign_in, can_back, busy.as_deref(), t, &mut act, || {
                        Act::SignIn(server_path.clone())
                    });
                });
                if matches!(act, Some(Act::Retry(_))) {
                    act = Some(Act::Retry(server.to_owned()));
                }
            }
            ServerState::Ready(shares) => {
                let filter = self.pane(s).filter().to_lowercase();
                let hidden = shares.iter().filter(|s| s.hidden).count();
                let show_hidden = self.settings.show_hidden;
                let visible: Vec<&Share> = shares
                    .iter()
                    .filter(|s| show_hidden || !s.hidden)
                    .filter(|s| filter.is_empty() || s.name.to_lowercase().contains(&filter))
                    .collect();
                background_menu(ui, &mut act);
                page_scroll(ui, |ui| {
                    ui.horizontal(|ui| {
                        if theme::command_button(
                            ui,
                            Some(glyph::MAP_DRIVE),
                            "Map network drive",
                            false,
                            false,
                            true,
                        )
                        .clicked()
                        {
                            act = Some(Act::Map(Some(format!(r"\\{server}\"))));
                        }
                        if theme::command_button(
                            ui,
                            Some(glyph::SIGN_IN),
                            "Sign in as someone else",
                            false,
                            false,
                            busy.is_none(),
                        )
                        .on_hover_text("Enter a different user name and password for this computer")
                        .clicked()
                        {
                            act = Some(Act::SignIn(server_path.clone()));
                        }
                        if let Some(b) = &busy {
                            ui.add(egui::Spinner::new().size(12.0).color(t.muted));
                            ui.label(RichText::new(b).size(t.small()).color(t.muted));
                        }
                    });
                    ui.add_space(14.0);
                    section(ui, "Shared folders", t, |_| {});
                    if visible.is_empty() {
                        let msg = if !filter.is_empty() {
                            format!("No shared folders match \"{filter}\"")
                        } else if hidden > 0 && !show_hidden {
                            format!(
                                "{server} only has administrative shares — press Ctrl+H to show them"
                            )
                        } else {
                            format!("{server} doesn't share any folders with you")
                        };
                        ui.label(RichText::new(msg).color(t.muted));
                        ui.add_space(18.0);
                    } else {
                        cards(ui, |ui| {
                            for share in &visible {
                                let tip = if share.remark.is_empty() {
                                    display_path(&share.path)
                                } else {
                                    format!("{}\n{}", share.remark, display_path(&share.path))
                                };
                                let card = tile(
                                    share.path.clone(),
                                    glyph::FOLDER_FILL,
                                    share.name.clone(),
                                    tip,
                                );
                                let resp = thispc::draw_card(ui, &card, thispc::TILE, None, t);
                                clicks(&resp, &share.path, &mut act);
                                let p = &share.path;
                                resp.context_menu(|ui| {
                                    open_menu(ui, p, &mut act);
                                    ui.separator();
                                    let unc = display_path(p).trim_end_matches('\\').to_owned();
                                    if ui.button(theme::mi("Map network drive…")).clicked() {
                                        act = Some(Act::Map(Some(unc.clone())));
                                    }
                                    if ui.button(theme::mi("Save as network location")).clicked() {
                                        act = Some(Act::SavePlace(unc));
                                    }
                                    if ui.button(theme::mi("Copy path")).clicked() {
                                        act = Some(Act::CopyPath(p.clone()));
                                    }
                                    ui.separator();
                                    if ui.button(theme::mi("Properties")).clicked() {
                                        act = Some(Act::Properties(p.clone()));
                                    }
                                });
                            }
                        });
                    }
                });
            }
        }
        self.page_act(s, act);
    }

    fn page_act(&mut self, s: usize, act: Option<Act>) {
        match act {
            Some(Act::Open(p)) => self.navigate(s, p),
            Some(Act::NewTab(p)) => self.open_tab(s, p, true),
            Some(Act::OtherSide(p)) => {
                self.split = true;
                self.navigate(1 - s, p);
            }
            Some(Act::Map(folder)) => self.open_map_dialog(folder),
            Some(Act::Disconnect(l)) => self.disconnect_drive(l, false),
            Some(Act::AddPlace) => self.open_place_dialog(None),
            Some(Act::SavePlace(a)) => self.save_place(a),
            Some(Act::EditPlace(i)) => self.open_place_dialog(Some(i)),
            Some(Act::RemovePlace(i)) => self.remove_place(i),
            Some(Act::SignIn(p)) => self.sign_in(p),
            Some(Act::Retry(server)) => self.load_shares(server),
            Some(Act::Back) => self.pane_mut(s).back(1),
            Some(Act::Properties(p)) => self.shell.send(Request::Verb {
                target: Target::Items(vec![p]),
                verb: "properties",
            }),
            Some(Act::CopyPath(p)) => {
                self.ctx.copy_text(display_path(&p));
                self.notify("Path copied.");
            }
            Some(Act::SharingSettings) => {
                let r = std::process::Command::new("control.exe")
                    .args([
                        "/name",
                        "Microsoft.NetworkAndSharingCenter",
                        "/page",
                        "Advanced",
                    ])
                    .spawn();
                if let Err(e) = r {
                    self.notify(format!("Couldn't open sharing settings: {e}"));
                }
            }
            Some(Act::Cmd(c)) => {
                self.active = s;
                self.run(c);
            }
            None => {}
        }
    }

    // ---- dialogs ----------------------------------------------------------------------

    pub(crate) fn network_dialogs(&mut self, ctx: &egui::Context) {
        if self.network.force.is_some() {
            self.force_dialog(ctx);
        } else if self.network.map.is_some() {
            self.map_dialog(ctx);
        } else if self.network.place.is_some() {
            self.place_dialog(ctx);
        } else if self.network.disconnect_open {
            self.disconnect_dialog(ctx);
        }
    }

    fn map_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let busy = self.network.busy.clone();
        let Some(d) = &mut self.network.map else {
            return;
        };
        let mut connect = false;
        let mut close = false;
        let r = Modal::new(Id::unique("map-drive")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Map network drive");
            ui.label(
                RichText::new(
                    "Give a shared folder its own drive letter so every program can use it.",
                )
                .color(t.muted),
            );
            ui.add_space(10.0);
            egui::Grid::new("map-grid")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    ui.label("Drive");
                    egui::ComboBox::from_id_salt("map-letter")
                        .selected_text(format!("{}:", d.letter))
                        .width(80.0)
                        .show_ui(ui, |ui| {
                            for &l in &d.letters {
                                ui.selectable_value(&mut d.letter, l, format!("{l}:"));
                            }
                        });
                    ui.end_row();
                    ui.label("Folder");
                    let edit = ui.add(
                        TextEdit::singleline(&mut d.folder)
                            .hint_text(r"\\server\share  or  https://server/folder")
                            .desired_width(320.0),
                    );
                    if std::mem::take(&mut d.focus) {
                        edit.request_focus();
                    }
                    if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        connect = true;
                    }
                    ui.end_row();
                });
            ui.add_space(6.0);
            ui.checkbox(&mut d.reconnect, "Reconnect at sign-in");
            ui.checkbox(
                &mut d.other_credentials,
                "Connect using different credentials",
            );
            if let Some(e) = &d.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(t.danger));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let ok = network::remote_from_input(&d.folder).is_some() && busy.is_none();
                if ui
                    .add_enabled(ok, Button::new("Connect").fill(t.accent_soft))
                    .clicked()
                {
                    connect = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
                if let Some(b) = &busy {
                    ui.add(egui::Spinner::new().size(14.0).color(t.muted));
                    ui.label(RichText::new(b).color(t.muted));
                }
            });
        });
        if (close || r.should_close()) && busy.is_none() {
            self.network.map = None;
            return;
        }
        if !connect || busy.is_some() {
            return;
        }
        let Some(remote) = network::remote_from_input(&d.folder) else {
            d.error = Some(r"Enter a shared folder such as \\server\share.".into());
            return;
        };
        d.error = None;
        let (letter, reconnect, other) = (d.letter, d.reconnect, d.other_credentials);
        self.network.busy = Some(format!("Connecting {letter}: to {remote}…"));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        let owner = crate::keyhook::main_window().0 as isize;
        thread::spawn(move || {
            let owner = windows::Win32::Foundation::HWND(owner as *mut _);
            let r = network::map_drive(owner, letter, &remote, reconnect, other);
            if tx
                .send(Msg::Network(NetMsg::Mapped(letter, remote, r)))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    fn place_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(d) = &mut self.network.place else {
            return;
        };
        let mut save = false;
        let mut close = false;
        let r = Modal::new(Id::unique("net-place")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(if d.edit.is_some() {
                "Edit network location"
            } else {
                "Add network location"
            });
            ui.label(
                RichText::new("Saved locations appear on the Network page and in the sidebar.")
                    .color(t.muted),
            );
            ui.add_space(10.0);
            egui::Grid::new("place-grid")
                .num_columns(2)
                .spacing([12.0, 10.0])
                .show(ui, |ui| {
                    ui.label("Address");
                    let edit = ui.add(
                        TextEdit::singleline(&mut d.address)
                            .hint_text(r"\\server\share, https://server/dav or ftp://server")
                            .desired_width(340.0),
                    );
                    if std::mem::take(&mut d.focus) {
                        edit.request_focus();
                    }
                    ui.end_row();
                    ui.label("Name");
                    let name = ui.add(
                        TextEdit::singleline(&mut d.name)
                            .hint_text(default_place_name(&d.address))
                            .desired_width(340.0),
                    );
                    if (edit.lost_focus() || name.lost_focus())
                        && ui.input(|i| i.key_pressed(Key::Enter))
                    {
                        save = true;
                    }
                    ui.end_row();
                });
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "https:// addresses open as WebDAV folders. FTP sites open in Windows Explorer.",
                )
                .size(t.small())
                .color(t.faint),
            );
            if let Some(e) = &d.error {
                ui.add_space(6.0);
                ui.label(RichText::new(e).color(t.danger));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(
                        !d.address.trim().is_empty(),
                        Button::new("Save").fill(t.accent_soft),
                    )
                    .clicked()
                {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    close = true;
                }
            });
        });
        if close || r.should_close() {
            self.network.place = None;
            return;
        }
        if !save {
            return;
        }
        let address = d.address.trim().trim_matches('"').to_owned();
        if !valid_place(&address) {
            d.error = Some(
                r"Enter a shared folder (\\server\share), a WebDAV address (https://…) or an FTP site (ftp://…)."
                    .into(),
            );
            return;
        }
        let name = match d.name.trim() {
            "" => default_place_name(&address),
            n => n.to_owned(),
        };
        let place = NetPlace { name, address };
        match d.edit {
            Some(i) if i < self.network_places.len() => self.network_places[i] = place,
            _ => self.network_places.push(place),
        }
        self.network.place = None;
    }

    fn disconnect_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let mapped = self.mapped_drives();
        let mut pick = None;
        let mut close = false;
        let r = Modal::new(Id::unique("disconnect-drive")).show(ctx, |ui| {
            ui.set_width(420.0);
            ui.heading("Disconnect network drive");
            ui.add_space(8.0);
            if mapped.is_empty() {
                ui.label(RichText::new("No network drives are mapped.").color(t.muted));
            }
            for (letter, _, target) in &mapped {
                ui.horizontal(|ui| {
                    theme::paint_glyph(
                        ui,
                        ui.cursor().min + Vec2::new(9.0, 10.0),
                        glyph::NETWORK,
                        14.0,
                        t.muted,
                    );
                    ui.add_space(22.0);
                    ui.label(RichText::new(format!("{letter}:")).strong());
                    ui.label(RichText::new(target).color(t.muted));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("Disconnect").clicked() {
                            pick = Some(*letter);
                        }
                    });
                });
            }
            ui.add_space(10.0);
            if ui.button("Close").clicked() {
                close = true;
            }
        });
        if let Some(l) = pick {
            self.disconnect_drive(l, false);
        }
        if close || r.should_close() {
            self.network.disconnect_open = false;
        }
    }

    fn force_dialog(&mut self, ctx: &egui::Context) {
        let Some((letter, msg)) = self.network.force.clone() else {
            return;
        };
        let mut choice = None;
        let r = Modal::new(Id::unique("force-disconnect")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(format!("Disconnect {letter}: anyway?"));
            ui.label(msg);
            ui.label("Disconnecting now closes those files; unsaved changes in them may be lost.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui
                    .add(
                        Button::new(RichText::new("Disconnect anyway").color(Color32::WHITE))
                            .fill(Color32::from_rgb(170, 40, 40)),
                    )
                    .clicked()
                {
                    choice = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(false);
                }
            });
        });
        match choice {
            Some(true) => {
                self.network.force = None;
                self.disconnect_drive(letter, true);
            }
            Some(false) => self.network.force = None,
            None if r.should_close() => self.network.force = None,
            None => {}
        }
    }
}

fn background_menu(ui: &mut Ui, act: &mut Option<Act>) {
    let rect = ui.max_rect();
    let bg = ui.interact(rect, ui.scope_id().with("net-bg"), Sense::click());
    bg.context_menu(|ui| {
        for (label, cmd) in [
            ("Refresh", Cmd::Refresh),
            ("Map network drive…", Cmd::MapNetworkDrive),
            ("Disconnect network drive…", Cmd::DisconnectNetworkDrive),
            ("Add network location…", Cmd::AddNetworkLocation),
        ] {
            if ui.button(theme::mi(label)).clicked() {
                *act = Some(Act::Cmd(cmd));
            }
        }
    });
}

fn page_scroll(ui: &mut Ui, f: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Frame::NONE
                .inner_margin(Margin {
                    left: 25,
                    right: 25,
                    top: 2,
                    bottom: 18,
                })
                .show(ui, f);
        });
}

/// Sign in / Retry / Go back under an error message.
fn action_row(
    ui: &mut Ui,
    sign_in: bool,
    can_back: bool,
    busy: Option<&str>,
    t: &Theme,
    act: &mut Option<Act>,
    sign_in_act: impl FnOnce() -> Act,
) {
    ui.horizontal(|ui| {
        let w = if sign_in { 300.0 } else { 200.0 };
        ui.add_space((ui.available_width() - w).max(0.0) / 2.0);
        if sign_in
            && ui
                .add_enabled(busy.is_none(), Button::new("Sign in…").fill(t.accent_soft))
                .clicked()
        {
            *act = Some(sign_in_act());
        }
        if ui.button("Retry").clicked() {
            *act = Some(Act::Retry(String::new()));
        }
        if ui.add_enabled(can_back, Button::new("Go back")).clicked() {
            *act = Some(Act::Back);
        }
    });
    if let Some(b) = busy {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - 220.0).max(0.0) / 2.0);
            ui.add(egui::Spinner::new().size(14.0).color(t.muted));
            ui.label(RichText::new(b).color(t.muted));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn place_names_and_validation() {
        assert_eq!(default_place_name(r"\\nas\media\"), "media");
        assert_eq!(
            default_place_name("https://dav.example.com/"),
            "dav.example.com"
        );
        assert_eq!(default_place_name("ftp://files.example.com/pub"), "pub");
        assert!(valid_place(r"\\nas\media"));
        assert!(valid_place("https://x/dav"));
        assert!(valid_place("ftp://x"));
        assert!(!valid_place(r"\\nas"));
        assert!(!valid_place(r"C:\Users"));
    }
}
