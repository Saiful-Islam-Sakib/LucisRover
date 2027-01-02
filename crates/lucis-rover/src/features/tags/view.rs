//! Tag UI: the dots drawn next to names, the "Tags" submenu, the new/edit tag dialog and the
//! sidebar section.

use egui::{Color32, FontId, Id, Pos2, RichText, Sense, Stroke, TextEdit, Ui, Vec2};

use crate::tags::{self, PALETTE, TagDef};
use crate::theme::{self, Theme, glyph};
use crate::ui::widgets::swatch;

pub(crate) use super::state::{TagEditor, TagMenu, TagSide};

const DOT_R: f32 = 4.5;

const DOT_STEP: f32 = 7.0;

/// Paints one tag dot: filled with its colour, or a ring for colourless tags.
pub(crate) fn dot(ui: &Ui, center: Pos2, r: f32, def: &TagDef, t: &Theme) {
    match def.color.map(|[r, g, b]| Color32::from_rgb(r, g, b)) {
        Some(c) => {
            ui.painter().circle_filled(center, r + 1.0, t.surface);
            ui.painter().circle_filled(center, r, c);
        }
        None => {
            ui.painter().circle_filled(center, r + 1.0, t.surface);
            ui.painter()
                .circle_stroke(center, r - 0.5, Stroke::new(1.5, t.muted));
        }
    }
}

/// Overlapping dots ending at `right`; returns the width used.
pub(crate) fn dots(ui: &Ui, right: f32, y: f32, defs: &[&TagDef], t: &Theme) -> f32 {
    if defs.is_empty() {
        return 0.0;
    }
    let n = defs.len().min(4);
    let w = DOT_R * 2.0 + DOT_STEP * (n - 1) as f32;
    let mut x = right - w + DOT_R;
    for d in defs.iter().take(n) {
        dot(ui, Pos2::new(x, y), DOT_R, d, t);
        x += DOT_STEP;
    }
    w + 6.0
}

/// The "Tags" submenu for the item at `path` (applies to the whole selection).
pub(crate) fn tags_menu(
    ui: &mut Ui,
    all: &tags::Tags,
    path: &std::path::Path,
    out: &mut Option<TagMenu>,
) {
    let t = Theme::get(ui.ctx());
    ui.set_width(210.0);
    for d in &all.defs {
        let on = all.has(path, &d.name);
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(210.0, 28.0), Sense::click());
        if resp.hovered() {
            theme::gloss_fill(ui.painter(), rect, 4.0, t.hover, &t);
        }
        dot(
            ui,
            Pos2::new(rect.left() + 14.0, rect.center().y),
            6.0,
            d,
            &t,
        );
        theme::paint_text(
            ui,
            egui::Rect::from_x_y_ranges(rect.left() + 30.0..=rect.right() - 28.0, rect.y_range()),
            &d.name,
            FontId::proportional(t.font - 0.5),
            t.text,
            false,
        );
        if on {
            theme::paint_glyph(
                ui,
                Pos2::new(rect.right() - 14.0, rect.center().y),
                glyph::CHECK,
                11.0,
                t.accent,
            );
        }
        if resp.clicked() {
            *out = Some(TagMenu::Toggle {
                tag: d.name.clone(),
                on: !on,
                path: path.to_path_buf(),
            });
            ui.close();
        }
    }
    ui.separator();
    if ui.button(theme::mi("New tag…")).clicked() {
        *out = Some(TagMenu::New(path.to_path_buf()));
        ui.close();
    }
}

pub(super) enum EditorAction {
    Close,
    Delete,
    Save,
}

pub(super) fn editor(ctx: &egui::Context, ed: &mut TagEditor) -> Option<EditorAction> {
    let t = Theme::get(ctx);
    let mut save = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
    let mut close = false;
    let mut delete = false;
    let editing = ed.original.is_some();
    let r = crate::ui::widgets::modal(ctx, Id::unique("tag-editor")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(if editing { "Edit tag" } else { "New tag" });
        if !editing && !ed.apply_to.is_empty() {
            let n = ed.apply_to.len();
            ui.label(
                RichText::new(format!(
                    "It will be added to the {n} selected item{}.",
                    if n == 1 { "" } else { "s" }
                ))
                .color(t.muted),
            );
        }
        ui.add_space(crate::theme::space::L);
        ui.label(RichText::new("Name").color(t.muted));
        let field = ui.add(
            TextEdit::singleline(&mut ed.name)
                .hint_text("e.g. Invoices, Project X")
                .desired_width(f32::INFINITY),
        );
        if ed.focus > 0 {
            field.request_focus();
            ed.focus -= 1;
        }
        if field.changed() {
            ed.error = None;
        }
        ui.add_space(crate::theme::space::L);
        ui.label(RichText::new("Colour").color(t.muted));
        ui.add_space(crate::theme::space::XS);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = crate::theme::space::M;
            for (label, c) in PALETTE {
                swatch(ui, &t, Some(c), label, &mut ed.color);
            }
            swatch(ui, &t, None, "No colour", &mut ed.color);
        });
        if let Some(e) = &ed.error {
            ui.add_space(crate::theme::space::M);
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
        }
        ui.add_space(crate::theme::space::XL);
        ui.horizontal(|ui| {
            if editing
                && crate::ui::widgets::ghost_button(
                    ui,
                    &t,
                    Some(glyph::DELETE),
                    "Delete tag",
                    false,
                )
                .clicked()
            {
                delete = true;
            }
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
                ui.add_space(crate::theme::space::S);
                if crate::ui::widgets::primary_button(
                    ui,
                    &t,
                    glyph::CHECK,
                    if editing { "Save" } else { "Create" },
                )
                .clicked()
                {
                    save = true;
                }
            });
        });
    });

    if close || r.should_close() {
        Some(EditorAction::Close)
    } else if delete {
        Some(EditorAction::Delete)
    } else if save {
        Some(EditorAction::Save)
    } else {
        None
    }
}

pub(super) fn section(ui: &mut Ui, tags: &tags::Tags, showing: &str) -> Option<TagSide> {
    let t = Theme::get(ui.ctx());
    let mut action = None;
    for d in &tags.defs {
        let count = tags.count(&d.name);
        let badge = (count > 0).then(|| count.to_string());
        let active = showing == tags::query_for(&d.name);
        let (resp, _) = crate::navtree::tree_row(
            ui,
            0,
            ' ',
            &d.name,
            active,
            badge.as_deref(),
            crate::navtree::Expand::Leaf,
            false,
        );
        dot(
            ui,
            Pos2::new(resp.rect.left() + 28.0, resp.rect.center().y),
            5.5,
            d,
            &t,
        );
        if resp.clicked() {
            action = Some(TagSide::Show(d.name.clone()));
        }
        resp.on_hover_text(format!(
            "{count} item{} tagged {}",
            if count == 1 { "" } else { "s" },
            d.name
        ))
        .context_menu(|ui| {
            if ui.button(theme::mi("Show tagged items")).clicked() {
                action = Some(TagSide::Show(d.name.clone()));
            }
            if ui.button(theme::mi("Edit tag…")).clicked() {
                action = Some(TagSide::Edit(d.name.clone()));
            }
            if ui.button(theme::mi("Delete tag")).clicked() {
                action = Some(TagSide::Delete(d.name.clone()));
            }
            ui.separator();
            if ui.button(theme::mi("New tag…")).clicked() {
                action = Some(TagSide::New);
            }
        });
    }
    action
}
