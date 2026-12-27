//! The This PC page: the user's folders, drives with capacity bars, network locations and WSL
//! distros as cards. It lives at the [`THIS_PC`](lucis_rover_core::path::THIS_PC) address, so it
//! has history, tabs and an Up button like any folder (a drive's root goes up to it).

use std::path::{Path, PathBuf};

use eframe::egui::{
    self, Color32, FontId, Margin, Pos2, Rect, ScrollArea, Sense, Stroke, StrokeKind, TextureId,
    Ui, Vec2,
};
use lucis_rover_core::format::format_size;

use crate::{
    app::App,
    commands::Cmd,
    fonts,
    services::places::KnownFolder,
    shellmenu::{Request, Target},
    theme::{self, Theme, glyph},
    ui::places::known_folder,
    win::DriveKind,
};

pub(crate) const TILE: Vec2 = Vec2::new(214.0, 54.0);
pub(crate) const DRIVE: Vec2 = Vec2::new(300.0, 78.0);
pub(crate) const GAP: f32 = 10.0;

enum Act {
    Open(PathBuf),
    NewTab(PathBuf),
    OtherSide(PathBuf),
    Eject(char),
    Disconnect(char),
    Storage,
    Properties(PathBuf),
    ShellMenu(PathBuf),
    DiskUsage(PathBuf),
    Cmd(Cmd),
}

pub(crate) struct Card {
    pub path: PathBuf,
    pub glyph: char,
    /// Ask the shell for the real icon (local drives and the user's folders).
    pub shell_icon: bool,
    pub title: String,
    /// Second line: free space, network target or filesystem.
    pub line: Option<String>,
    pub used: Option<f32>,
    pub tip: String,
    pub eject: Option<char>,
    /// Large card with a second line (drives); otherwise a one-line tile.
    pub drive: bool,
}

struct Section {
    title: &'static str,
    cards: Vec<Card>,
    size: Vec2,
}

impl App {
    /// Number of drives shown on the page (title row and status bar).
    pub(crate) fn this_pc_count(&self) -> usize {
        self.services
            .places
            .snapshot()
            .map_or(0, |p| p.drives.len())
    }

    fn this_pc_sections(&self, filter: &str) -> Vec<Section> {
        let Some(places) = self.services.places.snapshot() else {
            return Vec::new();
        };
        let keep = |c: &Card| filter.is_empty() || c.title.to_lowercase().contains(filter);
        let folders: Vec<Card> = places
            .quick
            .iter()
            .filter(|(kind, _)| *kind != KnownFolder::Home)
            .map(|(kind, p)| Card {
                path: p.clone(),
                glyph: known_folder(*kind).1,
                shell_icon: true,
                title: known_folder(*kind).0.to_owned(),
                line: None,
                used: None,
                tip: lucis_rover_core::path::display_path(p),
                eject: None,
                drive: false,
            })
            .filter(keep)
            .collect();
        let (mut local, mut network) = (Vec::new(), Vec::new());
        for d in &places.drives {
            let look = self.drive_look(d.letter, d.kind);
            let title = if self.preferences.settings.drive_letter_first {
                d.title_letter_first()
            } else {
                d.title()
            };
            let space = d
                .space
                .filter(|s| s.1 > 0 && look.alias_of.is_none() && look.network.is_none());
            let line = if let Some((free, total)) = space {
                Some(format!(
                    "{} free of {}",
                    format_size(free),
                    format_size(total)
                ))
            } else if let Some(target) = look.network.as_ref().or(look.alias_of.as_ref()) {
                Some(target.clone())
            } else if d.filesystem.is_empty() {
                Some("Not ready".to_owned())
            } else {
                Some(d.filesystem.clone())
            };
            let mut tip = d.filesystem.clone();
            if let Some(alias) = &look.alias_of {
                tip = format!("Folder alias → {alias}");
            }
            let card = Card {
                path: d.root.clone(),
                glyph: match d.kind {
                    DriveKind::Removable => glyph::USB,
                    DriveKind::Network => glyph::NETWORK,
                    DriveKind::Optical => glyph::DISC,
                    _ => glyph::DRIVE,
                },
                // A disconnected network drive can stall the shell; keep the glyph there.
                shell_icon: look.network.is_none() && d.kind != DriveKind::Network,
                title,
                line,
                used: space.map(|(free, total)| 1.0 - free as f32 / total as f32),
                tip,
                eject: look.ejectable.then_some(d.letter),
                drive: true,
            };
            if !keep(&card) {
                continue;
            }
            if look.network.is_some() || d.kind == DriveKind::Network {
                network.push(card);
            } else {
                local.push(card);
            }
        }
        let wsl: Vec<Card> = places
            .wsl
            .iter()
            .map(|p| Card {
                path: p.clone(),
                glyph: glyph::LINUX,
                shell_icon: false,
                title: crate::ui::places::wsl_caption(p),
                line: None,
                used: None,
                tip: lucis_rover_core::path::display_path(p),
                eject: None,
                drive: false,
            })
            .filter(keep)
            .collect();
        [
            ("Folders", folders, TILE),
            ("Devices and drives", local, DRIVE),
            ("Network locations", network, DRIVE),
            ("Linux (WSL)", wsl, TILE),
        ]
        .into_iter()
        .filter(|(_, cards, _)| !cards.is_empty())
        .map(|(title, cards, size)| Section { title, cards, size })
        .collect()
    }

    pub(crate) fn this_pc_page(&mut self, ui: &mut Ui, s: usize, t: &Theme) {
        if let Some(error) = self.services.places.error()
            && crate::ui::places::error(ui, error)
        {
            self.load_places();
        }
        if self.services.places.snapshot().is_none() {
            if self.services.places.error().is_none() {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.2);
                    ui.allocate_ui(egui::vec2(280.0, 0.0), |ui| {
                        crate::ui::widgets::progress_row(ui, "Reading the drives…", None, "")
                    });
                });
            }
            return;
        }
        let filter = self.pane(s).filter().to_lowercase();
        let sections = self.this_pc_sections(&filter);
        let mut act = None;

        let rect = ui.max_rect();
        let bg = ui.interact(rect, ui.scope_id().with("this-pc-bg"), Sense::click());
        if bg.secondary_clicked() && crate::keyhook::shift_held() {
            act = Some(Act::ShellMenu(lucis_rover_core::path::this_pc()));
        } else {
            bg.context_menu(|ui| {
                for (label, cmd) in [
                    ("Refresh", Cmd::Refresh),
                    ("Storage and drives…", Cmd::OpenStorage),
                    ("Map network drive…", Cmd::MapNetworkDrive),
                    ("Disconnect network drive…", Cmd::DisconnectNetworkDrive),
                    ("Add cloud connection…", Cmd::AddCloudConnection),
                ] {
                    if ui.button(theme::mi(label)).clicked() {
                        act = Some(Act::Cmd(cmd));
                    }
                }
                ui.separator();
                if ui.button(theme::mi("Properties")).clicked() {
                    act = Some(Act::Cmd(Cmd::FolderProperties));
                }
                if ui.button(theme::mi("Show more options")).clicked() {
                    act = Some(Act::Cmd(Cmd::FolderShellMenu));
                }
            });
        }

        let ppp = ui.ctx().pixels_per_point();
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
                    .show(ui, |ui| {
                        if sections.is_empty() {
                            ui.add_space(30.0);
                            ui.label(
                                egui::RichText::new(format!("Nothing matches \"{filter}\""))
                                    .color(t.muted),
                            );
                        }
                        for sec in &sections {
                            ui.label(
                                egui::RichText::new(sec.title)
                                    .font(FontId::new(t.font, fonts::semibold()))
                                    .color(t.muted),
                            );
                            ui.add_space(6.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = Vec2::splat(GAP);
                                for card in &sec.cards {
                                    let icon = card
                                        .shell_icon
                                        .then(|| {
                                            let px = if card.drive { 40.0 } else { 28.0 };
                                            self.services
                                                .icons
                                                .path_image(&card.path, (px * ppp) as u32)
                                        })
                                        .flatten();
                                    paint_card(ui, card, sec.size, icon, t, &mut act);
                                }
                            });
                            ui.add_space(18.0);
                        }
                    });
            });

        match act {
            Some(Act::Open(p)) => self.navigate(s, p),
            Some(Act::NewTab(p)) => self.open_tab(s, p, true),
            Some(Act::OtherSide(p)) => {
                self.navigation.split = true;
                self.navigate(1 - s, p);
            }
            Some(Act::Eject(letter)) => self.eject_drive(letter),
            Some(Act::Disconnect(letter)) => self.disconnect_drive(letter),
            Some(Act::Storage) => self.open_storage(),
            Some(Act::DiskUsage(p)) => self.disk_usage_for(p),
            Some(Act::Properties(p)) => self.send_shell(Request::Verb {
                target: Target::Items(vec![p]),
                verb: "properties",
            }),
            Some(Act::ShellMenu(p)) => self.send_shell(Request::Menu {
                origin: self.location(s),
                target: if lucis_rover_core::path::is_this_pc(&p) {
                    Target::Background(p)
                } else {
                    Target::Items(vec![p])
                },
                extended: crate::keyhook::shift_held(),
                at: None,
            }),
            Some(Act::Cmd(c)) => {
                self.navigation.active = s;
                self.run(c);
            }
            None => {}
        }
    }
}

fn paint_card(
    ui: &mut Ui,
    card: &Card,
    size: Vec2,
    icon: Option<TextureId>,
    t: &Theme,
    act: &mut Option<Act>,
) {
    let resp = draw_card(ui, card, size, icon, t);
    if resp.middle_clicked() {
        *act = Some(Act::NewTab(card.path.clone()));
    } else if resp.clicked() {
        *act = Some(Act::Open(card.path.clone()));
    } else if resp.secondary_clicked() && crate::keyhook::shift_held() {
        *act = Some(Act::ShellMenu(card.path.clone()));
        return;
    }
    resp.context_menu(|ui| {
        ui.set_min_width(200.0);
        let p = &card.path;
        if ui.button(theme::mi("Open")).clicked() {
            *act = Some(Act::Open(p.clone()));
        }
        if ui.button(theme::mi("Open in new tab")).clicked() {
            *act = Some(Act::NewTab(p.clone()));
        }
        if ui.button(theme::mi("Open in other pane")).clicked() {
            *act = Some(Act::OtherSide(p.clone()));
        }
        if card.drive {
            ui.separator();
            if let Some(letter) = card.eject
                && ui.button(theme::mi("Eject")).clicked()
            {
                *act = Some(Act::Eject(letter));
            }
            if card.glyph == glyph::NETWORK
                && let Some(letter) = drive_letter(p)
                && ui.button(theme::mi("Disconnect")).clicked()
            {
                *act = Some(Act::Disconnect(letter));
            }
            if ui.button(theme::mi("Storage and drives…")).clicked() {
                *act = Some(Act::Storage);
            }
        }
        if ui.button(theme::mi("Disk usage…")).clicked() {
            *act = Some(Act::DiskUsage(p.clone()));
        }
        ui.separator();
        if ui.button(theme::mi("Properties")).clicked() {
            *act = Some(Act::Properties(p.clone()));
        }
        if ui.button(theme::mi("Show more options")).clicked() {
            *act = Some(Act::ShellMenu(p.clone()));
        }
    });
}

/// `Z` for `Z:\`.
pub(crate) fn drive_letter(p: &Path) -> Option<char> {
    let s = p.to_str()?;
    let b = s.as_bytes();
    (b.len() <= 3 && b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic())
        .then(|| (b[0] as char).to_ascii_uppercase())
}

/// Paints a card and returns its response (with the tooltip attached).
pub(crate) fn draw_card(
    ui: &mut Ui,
    card: &Card,
    size: Vec2,
    icon: Option<TextureId>,
    t: &Theme,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let fill = if resp.is_pointer_button_down_on() {
        t.pressed
    } else if resp.hovered() {
        t.hover
    } else {
        t.surface
    };
    let border = if resp.hovered() {
        t.faint.gamma_multiply(0.6)
    } else {
        t.line
    };
    ui.painter()
        .rect(rect, 8, fill, Stroke::new(1.0, border), StrokeKind::Inside);

    let icon_size = if card.drive { 40.0 } else { 28.0 };
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.left() + 14.0 + icon_size / 2.0, rect.center().y),
        Vec2::splat(icon_size),
    );
    match icon {
        Some(tex) => {
            ui.painter().image(
                tex,
                icon_rect,
                Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        None => theme::paint_glyph(
            ui,
            icon_rect.center(),
            card.glyph,
            icon_size * 0.7,
            if card.drive { t.muted } else { t.accent },
        ),
    }

    let x = icon_rect.right() + 12.0;
    let w = rect.right() - 14.0 - x;
    let title_font = FontId::new(t.font - 0.5, fonts::semibold());
    if card.drive {
        let title = theme::galley(ui, &card.title, title_font, t.text, w);
        ui.painter()
            .galley(Pos2::new(x, rect.top() + 12.0), title, t.text);
        let bar_y = rect.top() + 39.0;
        if let Some(used) = card.used {
            let bar = Rect::from_min_size(Pos2::new(x, bar_y), Vec2::new(w, 6.0));
            ui.painter().rect_filled(bar, 3, t.line);
            let mut fill = bar;
            fill.set_width(bar.width() * used.clamp(0.0, 1.0));
            let color = if used > 0.9 { t.danger } else { t.accent };
            ui.painter().rect_filled(fill, 3, color);
        }
        if let Some(line) = &card.line {
            let g = theme::galley(ui, line, FontId::proportional(t.small()), t.muted, w);
            let y = if card.used.is_some() {
                bar_y + 12.0
            } else {
                bar_y - 4.0
            };
            ui.painter().galley(Pos2::new(x, y), g, t.muted);
        }
    } else {
        theme::paint_text(
            ui,
            Rect::from_x_y_ranges(x..=x + w, rect.y_range()),
            &card.title,
            title_font,
            t.text,
            false,
        );
    }

    if card.tip.is_empty() {
        resp
    } else {
        resp.on_hover_text(&card.tip)
    }
}
