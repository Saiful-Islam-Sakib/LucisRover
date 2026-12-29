//! Workspaces: named sets of tabs (both panes, split, view modes). The open workspace follows
//! every tab change (autosave), so switching away and back returns to where you left off. Tabs
//! that weren't in a workspace are kept as "Previous tabs" when you switch, so nothing is lost.
//! Stored in `workspaces.json`.

use crate::ui::widgets::ButtonRole;
use egui::{FontId, Id, Modal, Pos2, Rect, RichText, Sense, TextEdit, Ui, Vec2};

use crate::theme::{self, Theme, glyph, space};

use super::state::*;

pub(super) enum DialogAction {
    Close,
    Save,
}

pub(super) fn dialog(ctx: &egui::Context, d: &mut WsDialog) -> Option<DialogAction> {
    let t = Theme::get(ctx);
    let mut save = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let mut close = false;
    let renaming = d.rename.is_some();
    let r = Modal::new(Id::unique("ws-dialog")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(if renaming {
            "Rename workspace"
        } else {
            "Save tabs as workspace"
        });
        if !renaming {
            ui.label(
                RichText::new(
                    "Your tabs in both panes are saved, and the workspace keeps up with \
                     changes while it's open.",
                )
                .color(t.muted),
            );
        }
        ui.add_space(space::L);
        ui.label(RichText::new("Name").color(t.muted));
        let field = ui.add(
            TextEdit::singleline(&mut d.name)
                .hint_text("e.g. Client work, Photos")
                .desired_width(f32::INFINITY),
        );
        if d.focus > 0 {
            field.request_focus();
            if d.focus == 3 {
                let id = field.id;
                if let Some(mut st) = TextEdit::load_state(ui.ctx(), id) {
                    let n = d.name.chars().count();
                    st.cursor.set_char_range(Some(egui::text::CCursorRange::two(
                        egui::text::CCursor::new(0),
                        egui::text::CCursor::new(n),
                    )));
                    st.store(ui.ctx(), id);
                }
            }
            d.focus -= 1;
        }
        if field.changed() {
            d.error = None;
        }
        if let Some(e) = &d.error {
            ui.add_space(space::M);
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
        }
        ui.add_space(space::XL);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui::widgets::ghost_button(
                ui,
                &t,
                Some(crate::theme::glyph::CLOSE),
                "Cancel",
                false,
            )
            .clicked()
            {
                close = true;
            }
            ui.add_space(space::S);
            if crate::ui::widgets::primary_button(
                ui,
                &t,
                glyph::CHECK,
                if renaming { "Rename" } else { "Save" },
            )
            .clicked()
            {
                save = true;
            }
        });
    });

    if close || r.should_close() {
        Some(DialogAction::Close)
    } else if save {
        Some(DialogAction::Save)
    } else {
        None
    }
}

pub(super) fn switcher(
    ui: &mut Ui,
    workspaces: &Workspaces,
    rect: Rect,
    elevated: bool,
) -> Option<WsAction> {
    let t = Theme::get(ui.ctx());
    let label = workspaces
        .current
        .clone()
        .unwrap_or_else(|| "Lucis Rover".to_owned());
    let font = FontId::proportional(t.small() + 1.0);
    let text_w = theme::galley(ui, &label, font.clone(), t.muted, rect.width() - 60.0)
        .size()
        .x;
    let hit = Rect::from_min_size(
        Pos2::new(rect.left() - 6.0, rect.center().y - 14.0),
        Vec2::new((text_w + 58.0).min(rect.width()), 28.0),
    );
    let resp = ui.interact(hit, Id::unique("ws-switcher"), Sense::click());
    if resp.hovered() || resp.is_pointer_button_down_on() {
        theme::gloss_fill(ui.painter(), hit, t.round(6.0, hit.height()), t.hover, &t);
    }
    let open = workspaces.current.is_some();
    theme::paint_glyph(
        ui,
        Pos2::new(rect.left() + 8.0, rect.center().y),
        if open { WORKSPACE } else { glyph::FOLDER_FILL },
        16.0,
        t.accent,
    );
    let text_rect = Rect::from_x_y_ranges(
        rect.left() + 25.0..=rect.left() + 25.0 + text_w + 1.0,
        rect.y_range(),
    );
    theme::paint_text(
        ui,
        text_rect,
        &label,
        font,
        if open { t.text } else { t.muted },
        false,
    );
    theme::paint_glyph(
        ui,
        Pos2::new(text_rect.right() + 12.0, rect.center().y + 1.0),
        glyph::CHEVRON_DOWN,
        8.0,
        t.faint,
    );
    if elevated && text_rect.right() + 90.0 <= rect.right() {
        // Like Explorer's "(Administrator)", so an elevated window is never mistaken.
        let x = text_rect.right() + 24.0;
        let pill = Rect::from_min_size(Pos2::new(x, rect.center().y - 10.0), Vec2::new(66.0, 20.0));
        ui.painter()
            .rect_filled(pill, 10, t.warn.gamma_multiply(0.22));
        theme::paint_glyph(
            ui,
            Pos2::new(pill.left() + 11.0, pill.center().y),
            glyph::SHIELD,
            11.0,
            t.warn,
        );
        ui.painter().text(
            Pos2::new(pill.left() + 21.0, pill.center().y),
            egui::Align2::LEFT_CENTER,
            "Admin",
            FontId::proportional(t.small() - 0.5),
            t.warn,
        );
        ui.interact(pill, Id::unique("admin-pill"), Sense::hover())
            .on_hover_text("This window runs as administrator: file changes aren't limited by your normal permissions");
    }
    let resp = resp
        .on_hover_text("Workspaces (Alt+Shift+1…9)")
        .button_role("Workspaces");
    let mut action = None;
    egui::Popup::menu(&resp)
        .width(260.0)
        .show(|ui| menu(ui, workspaces, &mut action));

    action
}

fn menu(ui: &mut Ui, workspaces: &Workspaces, action: &mut Option<WsAction>) {
    let t = Theme::get(ui.ctx());
    if workspaces.list.is_empty() {
        ui.label(
            RichText::new("Save your tabs as a workspace to switch between sets of folders.")
                .size(t.small())
                .color(t.muted),
        );
        ui.separator();
    }
    for (i, w) in workspaces.list.iter().enumerate() {
        let cur = workspaces.is_current(&w.name);
        let sc = if i < SHORTCUTS {
            format!("Alt+Shift+{}", i + 1)
        } else {
            String::new()
        };
        let resp = ui.add(
            egui::Button::selectable(cur, w.name.as_str())
                .shortcut_text(sc)
                .min_size(Vec2::new(ui.available_width(), 0.0)),
        );
        let n = w.layout.tab_count();
        let resp = resp.on_hover_text(format!("{n} tab{}", if n == 1 { "" } else { "s" }));
        if resp.clicked() {
            *action = Some(WsAction::Open(w.name.clone()));
        }
    }
    if !workspaces.list.is_empty() {
        ui.separator();
    }
    if ui.button(theme::mi("Save tabs as workspace…")).clicked() {
        *action = Some(WsAction::SaveAs);
    }
    if let Some(c) = &workspaces.current {
        if ui.button(theme::mi("Rename workspace…")).clicked() {
            *action = Some(WsAction::Rename(c.clone()));
        }
        if ui.button(theme::mi("Delete workspace")).clicked() {
            *action = Some(WsAction::Delete(c.clone()));
        }
        let label = if workspaces.previous.is_some() {
            "Close workspace (back to previous tabs)"
        } else {
            "Close workspace"
        };
        if ui.button(theme::mi(label)).clicked() {
            *action = Some(WsAction::Close);
        }
    }
}

pub(super) fn section(ui: &mut Ui, workspaces: &Workspaces) -> Option<WsAction> {
    let mut action = None;
    for (i, w) in workspaces.list.iter().enumerate() {
        let cur = workspaces.is_current(&w.name);
        let n = w.layout.tab_count();
        let badge = n.to_string();
        let (resp, _) = crate::navtree::tree_row(
            ui,
            0,
            WORKSPACE,
            &w.name,
            cur,
            Some(&badge),
            crate::navtree::Expand::Leaf,
            false,
        );
        let mut tip = format!("{n} tab{}", if n == 1 { "" } else { "s" });
        if i < SHORTCUTS {
            tip.push_str(&format!("\nAlt+Shift+{}", i + 1));
        }
        if resp.clicked() {
            action = Some(WsAction::Open(w.name.clone()));
        }
        resp.on_hover_text(tip).context_menu(|ui| {
            if !cur && ui.button(theme::mi("Open workspace")).clicked() {
                action = Some(WsAction::Open(w.name.clone()));
            }
            if cur && ui.button(theme::mi("Close workspace")).clicked() {
                action = Some(WsAction::Close);
            }
            if ui.button(theme::mi("Rename workspace…")).clicked() {
                action = Some(WsAction::Rename(w.name.clone()));
            }
            if ui.button(theme::mi("Delete workspace")).clicked() {
                action = Some(WsAction::Delete(w.name.clone()));
            }
            ui.separator();
            if ui.button(theme::mi("Save tabs as workspace…")).clicked() {
                action = Some(WsAction::SaveAs);
            }
        });
    }
    if workspaces.previous.is_some() && workspaces.current.is_some() {
        let (resp, _) = crate::navtree::tree_row(
            ui,
            0,
            glyph::HISTORY,
            "Previous tabs",
            false,
            None,
            crate::navtree::Expand::Leaf,
            false,
        );
        if resp
            .on_hover_text("The tabs you had open before switching to a workspace")
            .clicked()
        {
            action = Some(WsAction::Previous);
        }
    }
    action
}

/// Segoe "Task View" glyph.
pub(crate) const WORKSPACE: char = '\u{E7C4}';
