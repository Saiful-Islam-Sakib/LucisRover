//! The left sidebar: favorites, quick access, recent folders, drives and WSL distros.

use std::{path::PathBuf, thread};

use eframe::egui::{
    self, Align, Label, Layout, ProgressBar, Response, RichText, ScrollArea, Sense, Ui, UiBuilder,
    vec2,
};
use myproject_core::{format::format_size, path::display_path};

use crate::{
    app::{App, Msg},
    design::{ACCENT, HOVER, MUTED, SELECTED},
    icons::{self, Icon},
    win::{self, DriveInfo},
};

const RECENT_SHOWN: usize = 8;

pub(crate) struct Places {
    pub quick: Vec<(&'static str, PathBuf, Icon)>,
    pub drives: Vec<DriveInfo>,
    pub wsl: Vec<PathBuf>,
}

enum PlaceAction {
    Open(PathBuf),
    NewTab(PathBuf),
    OtherSide(PathBuf),
    Eject(char),
    Storage,
    Pin(PathBuf),
    Unpin(usize),
    MoveFavorite(usize, isize),
    ClearRecent,
    Rescan,
}

fn name_of(p: &std::path::Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| display_path(p))
}

/// Shared click handling: click opens, middle-click opens a new tab, right-click shows a menu.
fn place_item(
    ui: &mut Ui,
    selected: bool,
    icon: Icon,
    label: String,
    path: &std::path::Path,
    action: &mut Option<PlaceAction>,
    extra_menu: impl FnOnce(&mut Ui, &mut Option<PlaceAction>),
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::click());
    let fill = if selected {
        SELECTED
    } else if resp.hovered() {
        HOVER
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 5.0, fill);
    if selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, vec2(3.0, rect.height())),
            2.0,
            ACCENT,
        );
    }
    let mut row = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink2(vec2(9.0, 0.0)))
            .layout(Layout::left_to_right(Align::Center)),
    );
    icons::draw(&mut row, icon, 17.0, if selected { ACCENT } else { MUTED });
    row.add(Label::new(label).truncate());
    let resp = resp.on_hover_text(display_path(path));
    if resp.middle_clicked() {
        *action = Some(PlaceAction::NewTab(path.to_path_buf()));
    } else if resp.clicked() {
        *action = Some(PlaceAction::Open(path.to_path_buf()));
    }
    resp.context_menu(|ui| {
        if ui.button("Open in new tab").clicked() {
            *action = Some(PlaceAction::NewTab(path.to_path_buf()));
        }
        if ui.button("Open in other pane").clicked() {
            *action = Some(PlaceAction::OtherSide(path.to_path_buf()));
        }
        extra_menu(ui, action);
    });
    resp
}

impl App {
    pub(crate) fn load_places(&self) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let quick = [
                ("Home", dirs::home_dir(), Icon::Home),
                ("Desktop", dirs::desktop_dir(), Icon::Desktop),
                ("Documents", dirs::document_dir(), Icon::Documents),
                ("Downloads", dirs::download_dir(), Icon::Downloads),
                ("Pictures", dirs::picture_dir(), Icon::Pictures),
                ("Music", dirs::audio_dir(), Icon::Music),
                ("Videos", dirs::video_dir(), Icon::Videos),
            ]
            .into_iter()
            .filter_map(|(l, p, icon)| p.map(|p| (l, p, icon)))
            .collect();
            let places = Places {
                quick,
                drives: win::drives(),
                wsl: win::wsl_distros(),
            };
            if tx.send(Msg::Places(places)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn sidebar(&mut self, ui: &mut Ui) {
        let current = self.current(self.active);
        let is_cur = |p: &PathBuf| current.as_ref() == Some(p);
        let mut action = None;
        ScrollArea::vertical().show(ui, |ui| {
            ui.add_space(10.0);
            ui.label(RichText::new("BROWSE").size(11.0).strong().color(MUTED));
            ui.add_space(6.0);
            ui.label(RichText::new("Favorites").strong().color(MUTED));
            if self.favorites.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new("Pin folders here with Ctrl+D.")
                            .small()
                            .color(MUTED),
                    )
                    .wrap(),
                );
            }
            let n = self.favorites.len();
            for (i, p) in self.favorites.iter().enumerate() {
                place_item(
                    ui,
                    is_cur(p),
                    Icon::Star,
                    name_of(p),
                    p,
                    &mut action,
                    |ui, a| {
                        ui.separator();
                        if ui
                            .add_enabled(i > 0, egui::Button::new("Move up"))
                            .clicked()
                        {
                            *a = Some(PlaceAction::MoveFavorite(i, -1));
                        }
                        if ui
                            .add_enabled(i + 1 < n, egui::Button::new("Move down"))
                            .clicked()
                        {
                            *a = Some(PlaceAction::MoveFavorite(i, 1));
                        }
                        if ui.button("Unpin").clicked() {
                            *a = Some(PlaceAction::Unpin(i));
                        }
                    },
                );
            }

            let Some(places) = &self.places else {
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Loading locations…");
                });
                return;
            };
            ui.add_space(8.0);
            ui.add_space(14.0);
            ui.label(RichText::new("Quick access").strong().color(MUTED));
            for (label, p, icon) in &places.quick {
                place_item(
                    ui,
                    is_cur(p),
                    *icon,
                    (*label).to_owned(),
                    p,
                    &mut action,
                    |ui, a| {
                        if ui.button("Pin to Favorites").clicked() {
                            *a = Some(PlaceAction::Pin(p.clone()));
                        }
                    },
                );
            }

            if !self.recent.is_empty() {
                ui.add_space(14.0);
                egui::CollapsingHeader::new(RichText::new("Recent").strong().color(MUTED))
                    .default_open(false)
                    .show(ui, |ui| {
                        for p in self.recent.iter().take(RECENT_SHOWN) {
                            place_item(
                                ui,
                                is_cur(p),
                                Icon::Recent,
                                name_of(p),
                                p,
                                &mut action,
                                |ui, a| {
                                    if ui.button("Pin to Favorites").clicked() {
                                        *a = Some(PlaceAction::Pin(p.clone()));
                                    }
                                    if ui.button("Clear recent folders").clicked() {
                                        *a = Some(PlaceAction::ClearRecent);
                                    }
                                },
                            );
                        }
                        ui.label(
                            RichText::new("Ctrl+P searches all recent folders")
                                .small()
                                .weak(),
                        );
                    });
            }

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Drives").strong().color(MUTED));
                if icons::labeled_button(ui, Icon::Storage, "Storage").clicked() {
                    action = Some(PlaceAction::Storage);
                }
                if icons::button(ui, Icon::Refresh, "Rescan drives", true).clicked() {
                    action = Some(PlaceAction::Rescan);
                }
            });
            for d in &places.drives {
                let look = self.drive_look(d.letter, d.kind);
                let tip = if let Some(network) = &look.network {
                    format!("Network drive → {network}")
                } else if let Some(alias) = &look.alias_of {
                    format!("Folder alias → {alias} (shares the target's capacity)")
                } else if d.filesystem.is_empty() {
                    "Not ready or unrecognized filesystem".to_owned()
                } else {
                    d.filesystem.clone()
                };
                place_item(
                    ui,
                    is_cur(&d.root),
                    Icon::Drive,
                    d.title(),
                    &d.root,
                    &mut action,
                    |_, _| {},
                )
                .on_hover_text(tip);
                ui.horizontal(|ui| {
                    if let Some(target) = &look.alias_of {
                        ui.label(RichText::new(format!("→ {target}")).small().weak());
                    } else if let Some(network) = &look.network {
                        ui.label(RichText::new(network).small().weak());
                    } else if let Some((free, total)) = d.space.filter(|s| s.1 > 0) {
                        let used = 1.0 - free as f32 / total as f32;
                        ui.add(
                            ProgressBar::new(used)
                                .desired_width((ui.available_width() - 6.0).max(20.0))
                                .desired_height(6.0)
                                .fill(if used > 0.9 {
                                    egui::Color32::from_rgb(200, 60, 60)
                                } else {
                                    ui.visuals().selection.bg_fill
                                }),
                        );
                        ui.label(
                            RichText::new(format!(
                                "{} free of {}",
                                format_size(free),
                                format_size(total)
                            ))
                            .small()
                            .weak(),
                        );
                    }
                    if look.ejectable
                        && icons::button(ui, Icon::Eject, "Safely eject", !look.ejecting).clicked()
                    {
                        action = Some(PlaceAction::Eject(d.letter));
                    }
                });
            }
            if !places.wsl.is_empty() {
                ui.add_space(14.0);
                ui.label(RichText::new("Linux (WSL)").strong().color(MUTED));
                for p in &places.wsl {
                    place_item(
                        ui,
                        is_cur(p),
                        Icon::Linux,
                        name_of(p),
                        p,
                        &mut action,
                        |_, _| {},
                    );
                }
            }
        });

        let s = self.active;
        match action {
            Some(PlaceAction::Open(p)) => self.navigate(s, p),
            Some(PlaceAction::NewTab(p)) => self.open_tab(s, p, true),
            Some(PlaceAction::OtherSide(p)) => {
                self.split = true;
                self.navigate(1 - s, p);
            }
            Some(PlaceAction::Eject(letter)) => self.eject_drive(letter),
            Some(PlaceAction::Storage) => self.open_storage(),
            Some(PlaceAction::Pin(p)) => {
                if !self.is_favorite(Some(&p)) {
                    self.favorites.push(p);
                }
            }
            Some(PlaceAction::Unpin(i)) => {
                self.favorites.remove(i);
            }
            Some(PlaceAction::MoveFavorite(i, d)) => {
                let j = (i as isize + d) as usize;
                self.favorites.swap(i, j);
            }
            Some(PlaceAction::ClearRecent) => self.recent.clear(),
            Some(PlaceAction::Rescan) => {
                self.places = None;
                self.load_places();
            }
            None => {}
        }
    }
}
