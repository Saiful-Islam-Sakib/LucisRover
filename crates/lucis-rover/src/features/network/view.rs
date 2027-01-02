//! The Network page (computers found on the local network, mapped drives and saved network
//! locations), a computer's page listing its shared folders (`\\server`), signing in to protected
//! shares, and the Map network drive / Disconnect / network location dialogs.

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, FontId, Id, Key, Margin, RichText, ScrollArea, Sense, TextEdit, Ui, Vec2,
};
use lucis_rover_core::path::{self as mpath, display_path};

use crate::{
    commands::Cmd,
    fonts,
    network::{Computer, Share},
    session::NetPlace,
    theme::{self, Theme, glyph, space},
    thispc::{self, Card},
    ui::widgets,
};

use crate::ui::widgets::section_with as section;

use super::state::*;
pub(crate) use super::state::{NetworkState, place_path};

pub(super) enum Act {
    Open(PathBuf),
    NewTab(PathBuf),
    OtherSide(PathBuf),
    Map(Option<PathBuf>),
    Disconnect(char),
    AddPlace,
    SavePlace(PathBuf),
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

pub(crate) fn place_glyph(place: &NetPlace) -> char {
    let a = place.address.to_string_lossy().trim().to_ascii_lowercase();
    if a.starts_with("http") || a.starts_with("ftp") {
        glyph::GLOBE
    } else {
        glyph::NETWORK
    }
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
    if ui
        .add(crate::ui::widgets::icon_text(
            crate::theme::glyph::OPEN,
            "Open",
        ))
        .clicked()
    {
        *act = Some(Act::Open(p.to_path_buf()));
    }
    if ui
        .add(crate::ui::widgets::icon_text(
            crate::theme::glyph::ADD,
            "Open in new tab",
        ))
        .clicked()
    {
        *act = Some(Act::NewTab(p.to_path_buf()));
    }
    if ui
        .add(crate::ui::widgets::icon_text(
            crate::theme::glyph::SPLIT,
            "Open in other pane",
        ))
        .clicked()
    {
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

pub(super) struct PageEnv<'a> {
    pub(super) filter: String,
    pub(super) mapped: Vec<(char, PathBuf, String)>,
    pub(super) places: &'a [NetPlace],
}

pub(super) fn page(
    ui: &mut Ui,
    network: &NetworkState,
    t: &Theme,
    env: PageEnv<'_>,
) -> Option<Act> {
    let filter = env.filter;
    let keep = |name: &str| filter.is_empty() || name.to_lowercase().contains(&filter);
    let mut act = None;
    background_menu(ui, &mut act);

    let computers: Vec<Computer> = network
        .computers
        .iter()
        .flatten()
        .filter(|c| keep(&c.name))
        .cloned()
        .collect();
    let mapped: Vec<_> = env
        .mapped
        .into_iter()
        .filter(|(l, _, target)| keep(target) || keep(&format!("{l}:")))
        .collect();
    let places: Vec<(usize, NetPlace)> = env
        .places
        .iter()
        .cloned()
        .enumerate()
        .filter(|(_, p)| keep(&p.name))
        .collect();
    let scanning = network.scanning;
    let first_scan = scanning && network.scans == 0;
    let discovery_error = network.discovery_error.clone();
    let connection_error = network.connection_error().map(str::to_owned);
    let connection_label = network.connection_label();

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
            if let Some(label) = &connection_label {
                crate::ui::widgets::busy_ring(ui, 12.0);
                ui.label(RichText::new(label).size(t.small()).color(t.muted));
            }
        });
        if let Some(error) = &connection_error {
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
        }
        ui.add_space(14.0);

        section(ui, "Computers", t, |ui| {
            if scanning {
                crate::ui::widgets::busy_ring(ui, 12.0);
            }
        });
        if let Some(error) = &discovery_error {
            ui.horizontal_wrapped(|ui| {
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
                if ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::REFRESH,
                        "Retry",
                    ))
                    .clicked()
                {
                    act = Some(Act::Cmd(Cmd::Refresh));
                }
            });
        }
        if computers.is_empty() {
            let msg = if first_scan && filter.is_empty() {
                "Looking for computers and devices on your network…".to_owned()
            } else if !filter.is_empty() {
                format!("No computers match \"{filter}\"")
            } else if discovery_error.is_some() {
                "Discovery didn't finish. Retry, or type \\\\computer-name in the address bar."
                    .to_owned()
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
                            act = Some(Act::Map(Some(c.path.join(""))));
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
                        display_path(&place.address),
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
    act
}

pub(super) struct ServerEnv {
    pub(super) filter: String,
    pub(super) can_back: bool,
    pub(super) show_hidden: bool,
}

pub(super) fn server(
    ui: &mut Ui,
    network: &NetworkState,
    t: &Theme,
    server: &str,
    env: ServerEnv,
) -> Option<Act> {
    let key = server.to_lowercase();
    let server_path = mpath::server_path(server);
    let mut act = None;
    let busy = network.connection_label();
    let refreshing = network.shares_loading(server);
    let can_back = env.can_back;
    if let Some(error) = network.connection_error() {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Warning, error);
    }
    match network.servers.get(&key) {
        None | Some(ServerState::Loading) => {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.2);
                ui.allocate_ui(egui::vec2(320.0, 0.0), |ui| {
                    let label = format!("Getting the folders {server} shares…");
                    crate::ui::widgets::progress_row(ui, &label, None, "")
                });
            });
        }
        Some(ServerState::Failed(e)) => {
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
        Some(ServerState::Ready(shares, error)) => {
            let filter = env.filter;
            let hidden = shares.iter().filter(|s| s.hidden).count();
            let show_hidden = env.show_hidden;
            let visible: Vec<&Share> = shares
                .iter()
                .filter(|s| show_hidden || !s.hidden)
                .filter(|s| filter.is_empty() || s.name.to_lowercase().contains(&filter))
                .collect();
            background_menu(ui, &mut act);
            page_scroll(ui, |ui| {
                if let Some(error) = error {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&error.message).color(t.warn));
                        ui.label(RichText::new("Previous rows may be out of date.").color(t.muted));
                        if ui
                            .add(crate::ui::widgets::icon_text(
                                crate::theme::glyph::REFRESH,
                                "Retry",
                            ))
                            .clicked()
                        {
                            act = Some(Act::Retry(server.to_owned()));
                        }
                    });
                }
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
                        act = Some(Act::Map(Some(PathBuf::from(format!(r"\\{server}\")))));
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
                        crate::ui::widgets::busy_ring(ui, 12.0);
                        ui.label(RichText::new(b).size(t.small()).color(t.muted));
                    }
                    if refreshing {
                        crate::ui::widgets::busy_ring(ui, 12.0);
                        ui.label(
                            RichText::new("Refreshing shared folders...")
                                .size(t.small())
                                .color(t.muted),
                        );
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
                                if ui.button(theme::mi("Map network drive…")).clicked() {
                                    act = Some(Act::Map(Some(p.clone())));
                                }
                                if ui.button(theme::mi("Save as network location")).clicked() {
                                    act = Some(Act::SavePlace(p.clone()));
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
    act
}

pub(super) enum EditAction {
    Close,
    Submit,
}

pub(super) fn map_dialog(
    ctx: &egui::Context,
    d: &mut MapDialog,
    busy: Option<String>,
    connection_error: Option<String>,
) -> Option<EditAction> {
    let t = Theme::get(ctx);
    let mut connect = false;
    let mut close = false;
    let r = crate::ui::widgets::modal(ctx, Id::unique("map-drive")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.heading("Map network drive");
        ui.label(
            RichText::new("Give a shared folder its own drive letter so every program can use it.")
                .color(t.muted),
        );
        ui.add_space(space::L);
        egui::Grid::new("map-grid")
            .num_columns(2)
            .spacing([space::L, space::M])
            .show(ui, |ui| {
                if busy.is_some() {
                    ui.disable();
                }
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
                    TextEdit::singleline(d.folder.text_mut())
                        .hint_text(r"\\server\share  or  https://server/folder")
                        .desired_width(320.0),
                );
                if edit.changed() {
                    d.folder.apply_edit();
                }
                if std::mem::take(&mut d.focus) {
                    edit.request_focus();
                }
                if edit.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                    connect = true;
                }
                ui.end_row();
            });
        ui.add_space(space::S);
        ui.add_enabled(
            busy.is_none(),
            egui::Checkbox::new(&mut d.reconnect, "Reconnect at sign-in"),
        );
        ui.add_enabled(
            busy.is_none(),
            egui::Checkbox::new(
                &mut d.other_credentials,
                "Connect using different credentials",
            ),
        );
        if let Some(e) = d.error.as_deref().or(connection_error.as_deref()) {
            ui.add_space(space::M);
            widgets::message_bar(ui, widgets::Severity::Error, e);
        }
        widgets::dialog_buttons(ui, |ui| {
            if ui
                .add_enabled_ui(busy.is_none(), |ui| {
                    widgets::ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false)
                })
                .inner
                .clicked()
            {
                close = true;
            }
            let ok = d.remote().is_some() && busy.is_none();
            if ui
                .add_enabled_ui(ok, |ui| {
                    widgets::primary_button(ui, &t, glyph::CONNECT, "Connect")
                })
                .inner
                .clicked()
            {
                connect = true;
            }
            if let Some(b) = &busy {
                ui.label(RichText::new(b).color(t.muted));
                widgets::busy_ring(ui, 14.0);
            }
        });
    });

    if (close || r.should_close()) && busy.is_none() {
        Some(EditAction::Close)
    } else if !connect || busy.is_some() {
        None
    } else {
        Some(EditAction::Submit)
    }
}

pub(super) fn place_dialog(ctx: &egui::Context, d: &mut PlaceDialog) -> Option<EditAction> {
    let t = Theme::get(ctx);
    let mut save = false;
    let mut close = false;
    let r = crate::ui::widgets::modal(ctx, Id::unique("net-place")).show(ctx, |ui| {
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
        ui.add_space(space::L);
        egui::Grid::new("place-grid")
            .num_columns(2)
            .spacing([space::L, space::M])
            .show(ui, |ui| {
                ui.label("Address");
                let edit = ui.add(
                    TextEdit::singleline(d.address.text_mut())
                        .hint_text(r"\\server\share, https://server/dav or ftp://server")
                        .desired_width(340.0),
                );
                if edit.changed() {
                    d.address.apply_edit();
                }
                if std::mem::take(&mut d.focus) {
                    edit.request_focus();
                }
                ui.end_row();
                ui.label("Name");
                let name = ui.add(
                    TextEdit::singleline(&mut d.name)
                        .hint_text(default_place_name(d.address.text()))
                        .desired_width(340.0),
                );
                if (edit.lost_focus() || name.lost_focus())
                    && ui.input(|i| i.key_pressed(Key::Enter))
                {
                    save = true;
                }
                ui.end_row();
            });
        ui.add_space(space::XS);
        ui.label(
            RichText::new(
                "https:// addresses open as WebDAV folders. FTP sites open in Windows Explorer.",
            )
            .size(t.small())
            .color(t.faint),
        );
        if let Some(e) = &d.error {
            ui.add_space(space::M);
            widgets::message_bar(ui, widgets::Severity::Error, e);
        }
        widgets::dialog_buttons(ui, |ui| {
            if widgets::ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false).clicked() {
                close = true;
            }
            if ui
                .add_enabled_ui(!d.address.text().trim().is_empty(), |ui| {
                    widgets::primary_button(ui, &t, glyph::SAVE, "Save")
                })
                .inner
                .clicked()
            {
                save = true;
            }
        });
    });

    if close || r.should_close() {
        Some(EditAction::Close)
    } else if save {
        Some(EditAction::Submit)
    } else {
        None
    }
}

pub(super) struct DisconnectOutcome {
    pub(super) pick: Option<char>,
    pub(super) close: bool,
}

pub(super) fn disconnect_dialog(
    ctx: &egui::Context,
    mapped: Vec<(char, PathBuf, String)>,
    busy: Option<String>,
    connection_error: Option<&str>,
) -> DisconnectOutcome {
    let t = Theme::get(ctx);
    let mut pick = None;
    let mut close = false;
    let r = crate::ui::widgets::modal(ctx, Id::unique("disconnect-drive")).show(ctx, |ui| {
        ui.set_width(420.0);
        ui.heading("Disconnect network drive");
        ui.label(RichText::new("Windows cannot lock a mapping during disconnect. Don't remap this drive in another program while disconnecting.").color(t.muted));
        if let Some(label) = &busy {
            ui.label(RichText::new(label).color(t.muted));
        }
        if let Some(error) = connection_error {
            ui.add_space(space::M);
            widgets::message_bar(ui, widgets::Severity::Warning, error);
        }
        ui.add_space(space::L);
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
                    if ui
                        .add_enabled(busy.is_none(), crate::ui::widgets::icon_text(crate::theme::glyph::DISCONNECT, "Disconnect"))
                        .clicked()
                    {
                        pick = Some(*letter);
                    }
                });
            });
        }
        widgets::dialog_buttons(ui, |ui| {
            if widgets::ghost_button(ui, &t, Some(glyph::CLOSE), "Close", false).clicked() {
                close = true;
            }
        });
    });

    DisconnectOutcome {
        pick,
        close: close || r.should_close(),
    }
}

pub(super) fn force_dialog(
    ctx: &egui::Context,
    letter: char,
    remote: &Path,
    msg: String,
) -> Option<bool> {
    let t = Theme::get(ctx);
    let mut choice = None;
    let r = crate::ui::widgets::modal(ctx, Id::unique("force-disconnect")).show(ctx, |ui| {
        ui.set_max_width(420.0);
        ui.heading(format!("Disconnect {letter}: anyway?"));
        let target = display_path(remote);
        ui.add(
            egui::Label::new(RichText::new(format!("Original target: {target}")).color(t.muted))
                .truncate()
                .show_tooltip_when_elided(false),
        )
        .on_hover_text(target);
        ui.label(RichText::new(msg).color(t.muted));
        ui.add_space(space::M);
        widgets::message_bar(
            ui,
            widgets::Severity::Warning,
            "Disconnecting now closes those files; unsaved changes in them may be lost.",
        );
        ui.add_space(space::XS);
        ui.label(
            RichText::new(
                "Windows cannot lock this mapping. Don't remap this drive in another program while disconnecting.",
            )
            .small()
            .color(t.faint),
        );
        widgets::dialog_buttons(ui, |ui| {
            if widgets::ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false).clicked() {
                choice = Some(false);
            }
            if widgets::danger_button(ui, &t, glyph::DISCONNECT, "Disconnect anyway").clicked() {
                choice = Some(true);
            }
        });
    });

    choice.or_else(|| r.should_close().then_some(false))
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
                .add_enabled(
                    busy.is_none(),
                    crate::ui::widgets::icon_text(crate::theme::glyph::SIGN_IN, "Sign in…")
                        .fill(t.accent_soft),
                )
                .clicked()
        {
            *act = Some(sign_in_act());
        }
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::REFRESH,
                "Retry",
            ))
            .clicked()
        {
            *act = Some(Act::Retry(String::new()));
        }
        if ui
            .add_enabled(
                can_back,
                crate::ui::widgets::icon_text(crate::theme::glyph::BACK, "Go back"),
            )
            .clicked()
        {
            *act = Some(Act::Back);
        }
    });
    if let Some(b) = busy {
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.add_space((ui.available_width() - 220.0).max(0.0) / 2.0);
            crate::ui::widgets::busy_ring(ui, 14.0);
            ui.label(RichText::new(b).color(t.muted));
        });
    }
}
