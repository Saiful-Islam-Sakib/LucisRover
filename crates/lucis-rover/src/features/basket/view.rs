//! Basket: a shelf of files and folders collected from anywhere (context menu, Ctrl+B, or by
//! dropping onto it), kept between runs, then copied or moved together into the current folder.

use std::path::{Path, PathBuf};

use egui::{Rect, RichText, Sense, Ui};
use lucis_rover_ops::plan::Kind;

use crate::app::App;
use crate::navtree::{self, Expand};
use crate::theme::{self, Theme, glyph};

use super::state::*;

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

fn items(n: usize) -> String {
    if n == 1 {
        "1 item".to_owned()
    } else {
        format!("{n} items")
    }
}

impl App {
    pub(crate) fn add_to_basket(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            self.notify("Select something to add to the basket.");
            return;
        }
        let added = merge(&mut self.features.basket, paths);
        self.notify(match added {
            0 => "Already in the basket.".to_owned(),
            n => format!(
                "Added {} to the basket ({} in total).",
                items(n),
                self.features.basket.len()
            ),
        });
    }

    pub(crate) fn add_selection_to_basket(&mut self, s: usize) {
        let paths = self.selected_paths(s);
        self.add_to_basket(paths);
    }

    /// Copies or moves everything in the basket into pane `s`'s folder. Moved items leave the
    /// basket; copied ones stay so they can be copied again elsewhere.
    pub(crate) fn basket_here(&mut self, s: usize, kind: Kind) {
        let Some(dest) = self.current(s) else { return };
        if self.features.basket.is_empty() {
            self.notify("The basket is empty. Right-click files and choose Add to basket.");
            return;
        }
        let (present, gone): (Vec<PathBuf>, Vec<PathBuf>) = self
            .features
            .basket
            .iter()
            .cloned()
            .partition(|p| p.exists());
        let sources: Vec<PathBuf> = present
            .into_iter()
            .filter(|p| p.parent() != Some(dest.as_path()))
            .collect();
        if !gone.is_empty() {
            self.features.basket.retain(|p| !gone.contains(p));
            self.notify(format!(
                "{} no longer exist and left the basket.",
                items(gone.len())
            ));
        }
        if sources.is_empty() {
            self.notify("Everything in the basket is already in this folder.");
            return;
        }
        if kind == Kind::Move {
            self.features.basket.retain(|p| !sources.contains(p));
        }
        self.start_transfer(Some(kind), sources, dest, false);
    }

    /// Sidebar section; also a drop target while files are dragged.
    pub(crate) fn basket_section(&mut self, ui: &mut Ui) -> Option<BasketAction> {
        let t = Theme::get(ui.ctx());
        let dragging = self.navigation.drag.is_some();
        let external = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
        if self.features.basket.is_empty() && !dragging && !external {
            self.presentation.basket_rect = None;
            return None;
        }
        let top = ui.cursor().top();
        let mut action = None;
        let heading = format!("BASKET · {}", self.features.basket.len());
        if theme::side_heading(ui, &heading) {
            for (i, p) in self.features.basket.iter().enumerate() {
                let is_dir = p.is_dir();
                let missing = !is_dir && !p.exists();
                let g = if is_dir {
                    glyph::FOLDER
                } else {
                    glyph::DOCUMENT
                };
                let name = name_of(p);
                let (resp, _) =
                    navtree::tree_row(ui, 0, g, &name, false, None, Expand::Leaf, is_dir);
                let resp = resp.interact(Sense::drag());
                let tip = if missing {
                    format!("{}\n(no longer exists)", p.display())
                } else {
                    p.display().to_string()
                };
                let resp = resp.on_hover_text(tip);
                if resp.drag_started() && !missing {
                    action = Some(BasketAction::Drag(p.clone()));
                } else if resp.clicked() {
                    action = Some(BasketAction::Open(p.clone()));
                }
                resp.context_menu(|ui| {
                    if ui.button(theme::mi("Open")).clicked() {
                        action = Some(BasketAction::Open(p.clone()));
                    }
                    if ui.button(theme::mi("Open containing folder")).clicked() {
                        action = Some(BasketAction::Reveal(p.clone()));
                    }
                    if ui.button(theme::mi("Remove from basket")).clicked() {
                        action = Some(BasketAction::Remove(i));
                    }
                    ui.separator();
                    if ui.button("Clear basket").clicked() {
                        action = Some(BasketAction::Clear);
                    }
                });
            }
            if self.features.basket.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new("Drop files here to collect them")
                            .size(t.small())
                            .color(t.faint),
                    );
                });
            } else {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.spacing_mut().button_padding = egui::vec2(6.0, 2.0);
                    let small = |ui: &mut Ui, text: &str| {
                        ui.add(egui::Button::new(RichText::new(text).size(t.small())))
                    };
                    if small(ui, "Copy here")
                        .on_hover_text("Copy everything in the basket into the current folder")
                        .clicked()
                    {
                        action = Some(BasketAction::Transfer(Kind::Copy));
                    }
                    if small(ui, "Move here")
                        .on_hover_text("Move everything in the basket into the current folder")
                        .clicked()
                    {
                        action = Some(BasketAction::Transfer(Kind::Move));
                    }
                    if small(ui, "Clear")
                        .on_hover_text("Empty the basket (the files stay where they are)")
                        .clicked()
                    {
                        action = Some(BasketAction::Clear);
                    }
                });
                ui.add_space(4.0);
            }
        }
        let rect = Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=ui.cursor().top());
        self.presentation.basket_rect = Some(rect);
        if dragging || external {
            let mut hover = None;
            crate::dragdrop::target(ui, rect, Path::new(DROP_TARGET), &mut hover);
            if hover.is_some() {
                action = Some(BasketAction::DropHover);
            }
        }
        action
    }

    pub(crate) fn basket_action(&mut self, a: BasketAction) {
        let s = self.navigation.active;
        match a {
            BasketAction::Open(p) if p.is_dir() => self.navigate(s, p),
            BasketAction::Open(p) => self.open_files(vec![p]),
            BasketAction::Reveal(p) => {
                if let Some(dir) = p.parent() {
                    self.navigation.sides[s].address = None;
                    self.pane_mut(s).navigate_selecting(dir.to_path_buf(), p);
                }
            }
            BasketAction::Remove(i) => {
                if i < self.features.basket.len() {
                    self.features.basket.remove(i);
                }
            }
            BasketAction::Clear => self.features.basket.clear(),
            BasketAction::Transfer(kind) => self.basket_here(s, kind),
            BasketAction::Drag(p) => {
                egui::DragAndDrop::set_payload(&self.ctx, crate::dragdrop::Payload);
                self.navigation.drag = Some(crate::dragdrop::ItemDrag {
                    paths: vec![p],
                    from: None,
                });
            }
            BasketAction::DropHover => {
                self.navigation.drop_hover = Some(PathBuf::from(DROP_TARGET))
            }
        }
    }

    /// Files dropped from another app onto the basket.
    pub(crate) fn dropped_on_basket(&mut self, pos: Option<egui::Pos2>, files: &[PathBuf]) -> bool {
        if pos.is_some_and(|p| self.presentation.basket_rect.is_some_and(|r| r.contains(p))) {
            self.add_to_basket(files.to_vec());
            return true;
        }
        false
    }
}
