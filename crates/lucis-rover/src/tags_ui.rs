//! Tag UI: the dots drawn next to names, the "Tags" submenu, the new/edit tag dialog and the
//! sidebar section.

use std::path::PathBuf;

use egui::{Color32, FontId, Id, Modal, Pos2, RichText, Sense, Stroke, TextEdit, Ui, Vec2};

use crate::app::App;
use crate::tags::{self, PALETTE, TagDef};
use crate::theme::{self, Theme, glyph};

const DOT_R: f32 = 4.5;
const DOT_STEP: f32 = 7.0;

/// What the Tags submenu asked for.
pub(crate) enum TagMenu {
    /// Turn `tag` on or off for the selection (or `path` when it isn't selected).
    Toggle {
        tag: String,
        on: bool,
        path: PathBuf,
    },
    New(PathBuf),
}

/// What the sidebar's TAGS section asked for.
pub(crate) enum TagSide {
    Show(String),
    Edit(String),
    Delete(String),
    New,
}

pub(crate) struct TagEditor {
    /// The tag being edited; `None` creates a new one.
    original: Option<String>,
    name: String,
    color: Option<[u8; 3]>,
    /// A new tag is applied to these right away.
    apply_to: Vec<PathBuf>,
    error: Option<String>,
    focus: u8,
}

/// Paints one tag dot: filled with its colour, or a ring for colourless tags.
pub(crate) fn dot(ui: &Ui, center: Pos2, r: f32, def: &TagDef, t: &Theme) {
    match def.color32() {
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

impl App {
    pub(crate) fn apply_tag_menu(&mut self, s: usize, m: TagMenu) {
        let selection = |app: &Self, path: &PathBuf| {
            let sel = app.selected_paths(s);
            if sel.contains(path) {
                sel
            } else {
                vec![path.clone()]
            }
        };
        match m {
            TagMenu::Toggle { tag, on, path } => {
                let paths = selection(self, &path);
                self.tags.set(&paths, &tag, on);
            }
            TagMenu::New(path) => {
                let apply_to = selection(self, &path);
                self.open_tag_editor(None, apply_to);
            }
        }
    }

    pub(crate) fn open_tag_editor(&mut self, tag: Option<&str>, apply_to: Vec<PathBuf>) {
        let def = tag.and_then(|n| self.tags.def(n)).cloned();
        let taken: Vec<[u8; 3]> = self.tags.defs.iter().filter_map(|d| d.color).collect();
        let color = match &def {
            Some(d) => d.color,
            None => PALETTE.iter().map(|p| p.1).find(|c| !taken.contains(c)),
        };
        self.tag_editor = Some(TagEditor {
            original: def.as_ref().map(|d| d.name.clone()),
            name: def.map(|d| d.name).unwrap_or_default(),
            color,
            apply_to,
            error: None,
            focus: 3,
        });
    }

    /// Shows everything tagged `name` in the active tab, through the search box.
    pub(crate) fn show_tag(&mut self, name: &str) {
        let s = self.active;
        let real = self
            .current(s)
            .is_some_and(|p| p.is_absolute() && p.is_dir());
        if !real && let Some(home) = dirs::home_dir() {
            self.navigate(s, home);
        }
        let tab = self.sides[s].tabs.active_mut();
        tab.search.text = tags::query_for(name);
        tab.search.now();
    }

    pub(crate) fn tag_editor_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(ed) = &mut self.tag_editor else {
            return;
        };
        let mut save = ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        let mut close = false;
        let mut delete = false;
        let editing = ed.original.is_some();
        let r = Modal::new(Id::unique("tag-editor")).show(ctx, |ui| {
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
            ui.add_space(12.0);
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
            ui.add_space(12.0);
            ui.label(RichText::new("Colour").color(t.muted));
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for (label, c) in PALETTE {
                    swatch(ui, &t, Some(c), label, &mut ed.color);
                }
                swatch(ui, &t, None, "No colour", &mut ed.color);
            });
            if let Some(e) = &ed.error {
                ui.add_space(8.0);
                ui.label(RichText::new(e).color(t.danger));
            }
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if editing
                    && crate::search_ui::ghost_button(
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
                    if crate::search_ui::ghost_button(ui, &t, None, "Cancel", false).clicked() {
                        close = true;
                    }
                    ui.add_space(6.0);
                    if crate::search_ui::primary_button(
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
            self.tag_editor = None;
            return;
        }
        if delete && let Some(ed) = self.tag_editor.take() {
            if let Some(old) = ed.original {
                self.tags.delete(&old);
            }
            return;
        }
        if !save {
            return;
        }
        let Some(ed) = &mut self.tag_editor else {
            return;
        };
        let name = ed.name.trim().to_owned();
        if name.is_empty() {
            ed.error = Some("Type a name for the tag.".into());
            return;
        }
        let ok = match &ed.original {
            Some(old) => self.tags.edit(old, &name, ed.color),
            None => self.tags.create(&name, ed.color),
        };
        if !ok {
            ed.error = Some(format!("There's already a tag called \"{name}\"."));
            return;
        }
        let ed = self.tag_editor.take().expect("checked above");
        if ed.original.is_none() && !ed.apply_to.is_empty() {
            self.tags.set(&ed.apply_to, &name, true);
        }
    }

    /// The sidebar's TAGS section.
    pub(crate) fn tags_section(&self, ui: &mut Ui) -> Option<TagSide> {
        let t = Theme::get(ui.ctx());
        let s = self.active;
        let showing = {
            let text = &self.sides[s].tabs.active().search.text;
            text.trim().to_owned()
        };
        let mut action = None;
        for d in &self.tags.defs {
            let count = self.tags.count(&d.name);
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

    pub(crate) fn apply_tag_side(&mut self, a: TagSide) {
        match a {
            TagSide::Show(n) => self.show_tag(&n),
            TagSide::Edit(n) => self.open_tag_editor(Some(&n), Vec::new()),
            TagSide::Delete(n) => self.tags.delete(&n),
            TagSide::New => self.open_tag_editor(None, Vec::new()),
        }
    }
}

fn swatch(ui: &mut Ui, t: &Theme, c: Option<[u8; 3]>, label: &str, value: &mut Option<[u8; 3]>) {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let center = rect.center();
    let selected = *value == c;
    if selected {
        ui.painter()
            .circle_stroke(center, 12.5, Stroke::new(2.0, t.accent));
    }
    match c {
        Some([r, g, b]) => {
            ui.painter()
                .circle_filled(center, 9.0, Color32::from_rgb(r, g, b));
        }
        None => {
            ui.painter()
                .circle_stroke(center, 8.5, Stroke::new(1.5, t.muted));
            ui.painter().line_segment(
                [center + Vec2::new(-5.0, 5.0), center + Vec2::new(5.0, -5.0)],
                Stroke::new(1.5, t.muted),
            );
        }
    }
    if resp.on_hover_text(label).clicked() {
        *value = c;
    }
}
