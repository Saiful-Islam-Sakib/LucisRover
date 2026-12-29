//! Basket: a shelf of files and folders collected from anywhere (context menu, Ctrl+B, or by
//! dropping onto it), kept between runs, then copied or moved together into the current folder.

use std::path::{Path, PathBuf};

use egui::{Rect, RichText, Sense, Ui};
use lucis_rover_ops::plan::Kind;

use crate::navtree::{self, Expand};
use crate::theme::{self, Theme, glyph};

use super::state::*;

fn name_of(p: &Path) -> String {
    p.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| p.to_string_lossy().into_owned())
}

pub(super) fn items(n: usize) -> String {
    if n == 1 {
        "1 item".to_owned()
    } else {
        format!("{n} items")
    }
}

#[derive(Default)]
pub(super) struct Outcome {
    pub(super) action: Option<BasketAction>,
    pub(super) rect: Option<Rect>,
}

pub(super) fn section(
    ui: &mut Ui,
    basket: &[PathBuf],
    found: &std::collections::HashMap<PathBuf, Found>,
    dragging: bool,
) -> Outcome {
    let t = Theme::get(ui.ctx());
    let external = ui.ctx().input(|i| !i.raw.hovered_files.is_empty());
    if basket.is_empty() && !dragging && !external {
        return Outcome::default();
    }
    let top = ui.cursor().top();
    let mut action = None;
    let heading = format!("BASKET · {}", basket.len());
    if theme::side_heading(ui, &heading) {
        for (i, p) in basket.iter().enumerate() {
            // Never stat here: this runs every frame (see `Probe`).
            let is_dir = found.get(p) == Some(&Found::Folder);
            let missing = found.get(p) == Some(&Found::Missing);
            let g = if is_dir {
                glyph::FOLDER
            } else {
                glyph::DOCUMENT
            };
            let name = name_of(p);
            let (resp, _) = navtree::tree_row(ui, 0, g, &name, false, None, Expand::Leaf, is_dir);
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
                if ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::CLEAR,
                        "Clear basket",
                    ))
                    .clicked()
                {
                    action = Some(BasketAction::Clear);
                }
            });
        }
        if basket.is_empty() {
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
    if dragging || external {
        let mut hover = None;
        crate::dragdrop::target(ui, rect, Path::new(DROP_TARGET), &mut hover);
        if hover.is_some() {
            action = Some(BasketAction::DropHover);
        }
    }
    Outcome {
        action,
        rect: Some(rect),
    }
}
