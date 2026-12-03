//! The left sidebar: favorites, quick access, recent folders, drives and WSL distros.

use std::{path::PathBuf, thread};

use eframe::egui::{self, ProgressBar, Response, RichText, ScrollArea, Ui};
use myproject_core::{format::format_size, path::display_path};

use crate::{
    app::{App, Msg},
    win::{self, DriveInfo},
};

const RECENT_SHOWN: usize = 8;

pub(crate) struct Places {
    pub quick: Vec<(&'static str, PathBuf)>,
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
    label: String,
    path: &std::path::Path,
    action: &mut Option<PlaceAction>,
    extra_menu: impl FnOnce(&mut Ui, &mut Option<PlaceAction>),
) -> Response {
    let resp = ui
        .selectable_label(selected, label)
        .on_hover_text(display_path(path));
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
                ("🏠 Home", dirs::home_dir()),
                ("🖥 Desktop", dirs::desktop_dir()),
                ("📄 Documents", dirs::document_dir()),
                ("⬇ Downloads", dirs::download_dir()),
                ("🖼 Pictures", dirs::picture_dir()),
                ("🎵 Music", dirs::audio_dir()),
                ("🎞 Videos", dirs::video_dir()),
            ]
            .into_iter()
            .filter_map(|(l, p)| p.map(|p| (l, p)))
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
            ui.add_space(4.0);
            ui.label(RichText::new("Favorites").strong());
            if self.favorites.is_empty() {
                ui.add(
                    egui::Label::new(
                        RichText::new("Press Ctrl+D or ☆ to pin the current folder.")
                            .small()
                            .weak(),
                    )
                    .wrap(),
                );
            }
            let n = self.favorites.len();
            for (i, p) in self.favorites.iter().enumerate() {
                place_item(
                    ui,
                    is_cur(p),
                    format!("★ {}", name_of(p)),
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
            ui.label(RichText::new("Quick access").strong());
            for (label, p) in &places.quick {
                place_item(ui, is_cur(p), label.to_string(), p, &mut action, |ui, a| {
                    if ui.button("Pin to Favorites").clicked() {
                        *a = Some(PlaceAction::Pin(p.clone()));
                    }
                });
            }

            if !self.recent.is_empty() {
                ui.add_space(8.0);
                egui::CollapsingHeader::new(RichText::new("Recent").strong())
                    .default_open(false)
                    .show(ui, |ui| {
                        for p in self.recent.iter().take(RECENT_SHOWN) {
                            place_item(
                                ui,
                                is_cur(p),
                                format!("🕘 {}", name_of(p)),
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

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Drives").strong());
                if ui.small_button("Storage…").clicked() {
                    action = Some(PlaceAction::Storage);
                }
                if ui
                    .small_button("⟳")
                    .on_hover_text("Rescan drives")
                    .clicked()
                {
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
                    format!("{} {}", look.icon, d.title()),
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
                    if look.ejectable {
                        let button =
                            egui::Button::new(if look.ejecting { "…" } else { "⏏" }).small();
                        if ui
                            .add_enabled(!look.ejecting, button)
                            .on_hover_text("Safely eject")
                            .clicked()
                        {
                            action = Some(PlaceAction::Eject(d.letter));
                        }
                    }
                });
            }
            if !places.wsl.is_empty() {
                ui.add_space(8.0);
                ui.label(RichText::new("Linux (WSL)").strong());
                for p in &places.wsl {
                    place_item(
                        ui,
                        is_cur(p),
                        format!("🐧 {}", name_of(p)),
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
