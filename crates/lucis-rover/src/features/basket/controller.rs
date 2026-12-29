//! Application integration for the feature's bounded state and view outcomes.

use super::{
    state::*,
    view::{self, items},
};
use crate::app::App;
use egui::Ui;
use lucis_rover_ops::plan::Kind;
use std::path::PathBuf;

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
        // No disk check here (an offline share would freeze the app) and no trust in an older
        // background result: the transfer runs off the UI thread and reports anything missing.
        let sources: Vec<PathBuf> = self
            .features
            .basket
            .iter()
            .filter(|p| p.parent() != Some(dest.as_path()))
            .cloned()
            .collect();
        if sources.is_empty() {
            self.notify("Everything in the basket is already in this folder.");
            return;
        }
        if kind == Kind::Move {
            self.features.basket.retain(|p| !sources.contains(p));
        }
        self.start_transfer(Some(kind), sources, dest, None);
    }

    /// Sidebar section; also a drop target while files are dragged.
    pub(crate) fn basket_section(&mut self, ui: &mut Ui) -> Option<BasketAction> {
        let wake = crate::ui::repaint::wake(&self.ctx);
        let focused = self.ctx.input(|i| i.focused);
        if let Some(error) =
            self.features
                .basket_probe
                .refresh(&self.features.basket, focused, &wake)
        {
            self.notify(error);
        }
        let outcome = view::section(
            ui,
            &self.features.basket,
            &self.features.basket_probe.found,
            self.navigation.drag.is_some(),
        );
        self.presentation.basket_rect = outcome.rect;
        outcome.action
    }

    pub(crate) fn basket_action(&mut self, a: BasketAction) {
        let s = self.navigation.active;
        match a {
            BasketAction::Open(p)
                if self
                    .features
                    .basket_probe
                    .found
                    .get(&p)
                    .map_or_else(|| p.is_dir(), |found| *found == Found::Folder) =>
            {
                self.navigate(s, p)
            }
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
                    window: self.ctx.viewport_id(),
                    keys: egui::Modifiers::NONE,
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
