//! Virtual folders: saved search-box queries (a folder plus a query such as `ext:pdf dm:thisyear`
//! or `tag:red`). They're listed in the sidebar and open as a tab whose contents are the live
//! results, kept up to date from the file-name index, and come back with the tab after a restart.

use egui::{Id, RichText, Sense, TextEdit, Ui};

use crate::navtree::{self, Expand};
use crate::theme::{self, Theme, glyph};
use crate::ui::widgets::{ghost_button, primary_button};

use super::state::*;

pub(super) fn section(
    ui: &mut Ui,
    folders: &SearchFolders,
    current: Option<&str>,
) -> Option<SfAction> {
    let t = Theme::get(ui.ctx());
    let mut action = None;
    for (i, f) in folders.list.iter().enumerate() {
        let selected = current == Some(f.name.as_str());
        let (resp, _) = navtree::tree_row(
            ui,
            0,
            glyph::SEARCH,
            &f.name,
            selected,
            None,
            Expand::Leaf,
            false,
        );
        let resp = resp.interact(Sense::click()).on_hover_ui(|ui| {
            ui.label(RichText::new(&f.name).strong());
            ui.label(RichText::new(&f.query).monospace());
            ui.label(
                RichText::new(format!("in {}", f.folder.display()))
                    .size(t.small())
                    .color(t.muted),
            );
        });
        if resp.middle_clicked() {
            action = Some(SfAction::NewTab(i));
        } else if resp.clicked() {
            action = Some(SfAction::Open(i));
        }
        resp.context_menu(|ui| {
            if ui.button(theme::mi("Open")).clicked() {
                action = Some(SfAction::Open(i));
            }
            if ui.button(theme::mi("Open in new tab")).clicked() {
                action = Some(SfAction::NewTab(i));
            }
            if ui.button(theme::mi("Rename or edit…")).clicked() {
                action = Some(SfAction::Edit(i));
            }
            ui.separator();
            if ui.button(theme::mi("Remove saved search")).clicked() {
                action = Some(SfAction::Remove(i));
            }
        });
    }
    action
}

pub(super) struct Outcome {
    pub(super) save: bool,
    pub(super) close: bool,
}

pub(super) fn dialog(ctx: &egui::Context, d: &mut Dialog) -> Outcome {
    let t = Theme::get(ctx);
    let mut save = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let mut close = false;
    let r = crate::ui::widgets::modal(ctx, Id::unique("search-folder")).show(ctx, |ui| {
        ui.set_width(440.0);
        ui.heading(if d.editing.is_some() {
            "Saved search"
        } else {
            "Save search"
        });
        ui.label(
            RichText::new("Opens like a folder that always shows the current results.")
                .color(t.muted),
        );
        ui.add_space(crate::theme::space::L);
        ui.label("Name");
        let name = ui.add(TextEdit::singleline(&mut d.name).desired_width(f32::INFINITY));
        if std::mem::take(&mut d.focus) {
            name.request_focus();
        }
        ui.add_space(crate::theme::space::S);
        ui.label("Search");
        ui.add(
            TextEdit::singleline(&mut d.query)
                .font(egui::TextStyle::Monospace)
                .desired_width(f32::INFINITY),
        );
        ui.label(
            RichText::new(format!("In {} and everything below it", d.folder.display()))
                .size(t.small())
                .color(t.muted),
        );
        if let Some(e) = &d.error {
            ui.add_space(crate::theme::space::M);
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
        }
        crate::ui::widgets::dialog_buttons(ui, |ui| {
            if ghost_button(ui, &t, Some(glyph::CLOSE), "Cancel", false).clicked() {
                close = true;
            }
            if primary_button(ui, &t, glyph::CHECK, "Save").clicked() {
                save = true;
            }
        });
    });
    if r.should_close() {
        close = true;
    }

    Outcome { save, close }
}
