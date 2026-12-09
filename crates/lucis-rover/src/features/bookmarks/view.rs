//! The bookmark editor that opens from the address-bar star (or Ctrl+D), like a browser's:
//! name, sidebar group, color tag, note and a Ctrl+Alt+1..9 shortcut. Closing it any way
//! but "Remove" keeps the bookmark with the edits.

use std::path::PathBuf;

use eframe::egui::{self, Align2, Color32, FontId, Key, Pos2, Rect, RichText, Sense, Ui, Vec2};
use lucis_rover_core::path::display_path;

use crate::{
    app::App,
    bookmarks::Tag,
    fonts,
    theme::{self, Theme, glyph},
    ui::widgets::{chip, field, field_fill, ghost_button, heading, primary_button},
};

use super::state::BookmarkDraft;

const WIDTH: f32 = 384.0;

pub(crate) struct BmPopup {
    state: BookmarkDraft,
    anchor: Rect,
    opened: u64,
    focus_name: bool,
}

pub(crate) fn tag_color(tag: Tag) -> Color32 {
    let [r, g, b] = tag.rgb();
    Color32::from_rgb(r, g, b)
}

enum Close {
    Keep,
    Remove,
}

impl App {
    /// Bookmarks `path` (if it isn't yet) and opens the editor under `anchor`. Pressing the
    /// star again while the editor is open just closes it.
    pub(crate) fn edit_bookmark(&mut self, path: PathBuf, anchor: Rect) {
        if let Some(p) = self.presentation.bm_popup.take() {
            let same = p.state.path == path;
            self.commit_bookmark(p);
            if same {
                return;
            }
        }
        let state = BookmarkDraft::new(path, &mut self.features.bookmarks);
        let anchor = if anchor.is_finite() && anchor.is_positive() {
            anchor
        } else {
            let c = self.ctx.content_rect();
            Rect::from_center_size(
                Pos2::new(c.center().x + WIDTH / 2.0, c.top() + 80.0),
                Vec2::ZERO,
            )
        };
        self.presentation.bm_popup = Some(BmPopup {
            state,
            anchor,
            opened: self.ctx.cumulative_pass_nr(),
            focus_name: true,
        });
    }

    fn commit_bookmark(&mut self, p: BmPopup) {
        p.state.commit(&mut self.features.bookmarks);
    }

    pub(crate) fn bookmark_popup(&mut self, ctx: &egui::Context) {
        let Some(mut p) = self.presentation.bm_popup.take() else {
            return;
        };
        if self.features.bookmarks.find(&p.state.path).is_none() {
            return;
        }
        let t = Theme::get(ctx);
        let folders = self.features.bookmarks.folders();
        let index = self.features.bookmarks.find(&p.state.path).unwrap_or(0);
        let owners: Vec<Option<String>> = (1..=9u8)
            .map(|n| {
                self.features
                    .bookmarks
                    .shortcut_owner(n, index)
                    .map(|b| b.name.clone())
            })
            .collect();
        let screen = ctx.content_rect();
        // Right-align under the star; flip left-aligned when that would leave the window.
        let (pos, pivot) = if p.anchor.right() - WIDTH > screen.left() + 8.0 {
            (
                Pos2::new(p.anchor.right(), p.anchor.bottom() + 8.0),
                Align2::RIGHT_TOP,
            )
        } else {
            (
                Pos2::new(p.anchor.left(), p.anchor.bottom() + 8.0),
                Align2::LEFT_TOP,
            )
        };
        let mut close = None;
        let area = egui::Area::new(egui::Id::unique("bookmark-editor"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .pivot(pivot)
            .constrain(true)
            .show(ctx, |ui| {
                let fill = ui.visuals().window_fill.to_opaque().gamma_multiply(0.97);
                egui::Frame::popup(ui.style())
                    .fill(fill)
                    .inner_margin(egui::Margin::same(18))
                    .show(ui, |ui| {
                        ui.set_width(WIDTH);
                        close = editor(ui, &t, &mut p, &folders, &owners);
                    });
            });
        let fresh = ctx.cumulative_pass_nr() == p.opened;
        if close.is_none()
            && !fresh
            && (area.response.clicked_elsewhere() || ctx.input(|i| i.key_pressed(Key::Escape)))
        {
            close = Some(Close::Keep);
        }
        match close {
            None => self.presentation.bm_popup = Some(p),
            Some(Close::Keep) => self.commit_bookmark(p),
            Some(Close::Remove) => {
                p.state.remove(&mut self.features.bookmarks);
                self.notify(format!("Removed bookmark \"{}\"", p.state.draft.name));
            }
        }
    }
}

fn editor(
    ui: &mut Ui,
    t: &Theme,
    p: &mut BmPopup,
    folders: &[String],
    owners: &[Option<String>],
) -> Option<Close> {
    let mut close = None;
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
        theme::gloss_fill(ui.painter(), r, 11.0, t.accent_soft, t);
        theme::paint_glyph(ui, r.center(), glyph::STAR_FILLED, 16.0, t.accent);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new(if p.state.created {
                    "Bookmark added"
                } else {
                    "Edit bookmark"
                })
                .font(FontId::new(t.font + 2.0, fonts::semibold()))
                .color(t.text),
            );
            let kind = if p.state.path.is_file() {
                "File"
            } else {
                "Folder"
            };
            let (r, _) = ui.allocate_exact_size(Vec2::new(WIDTH - 90.0, 16.0), Sense::hover());
            theme::paint_text(
                ui,
                r,
                &format!("{kind} · {}", display_path(&p.state.path)),
                FontId::proportional(t.small()),
                t.muted,
                false,
            );
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if theme::icon_button_sized(ui, glyph::CLOSE, true, 28.0, 11.0)
                .on_hover_text("Done (Esc)")
                .clicked()
            {
                close = Some(Close::Keep);
            }
        });
    });

    heading(ui, t, "Name");
    if p.focus_name {
        p.focus_name = false;
        ui.memory_mut(|m| m.request_focus(ui.make_persistent_id(("search-field", "bm-name"))));
    }
    let name = field(
        ui,
        t,
        "bm-name",
        &mut p.state.draft.name,
        "Name",
        Some(glyph::STAR),
        WIDTH,
    );
    if name.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
        close = Some(Close::Keep);
    }

    heading(ui, t, "Folder");
    field(
        ui,
        t,
        "bm-folder",
        &mut p.state.draft.folder,
        "Top level — use / to nest, e.g. Work/Clients",
        Some(glyph::FOLDER),
        WIDTH,
    );
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        let cur = crate::bookmarks::normalize_folder(&p.state.draft.folder);
        if chip(ui, t, "Top level", cur.is_empty()).clicked() {
            p.state.draft.folder.clear();
        }
        for f in folders.iter().take(12) {
            if chip(ui, t, f, cur == *f).clicked() {
                p.state.draft.folder = f.clone();
            }
        }
    });

    heading(ui, t, "Color");
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let none = color_dot(ui, t, None, p.state.draft.color.is_none()).on_hover_text("No color");
        if none.clicked() {
            p.state.draft.color = None;
        }
        for tag in Tag::ALL {
            if color_dot(ui, t, Some(tag), p.state.draft.color == Some(tag))
                .on_hover_text(tag.label())
                .clicked()
            {
                p.state.draft.color = Some(tag);
            }
        }
    });

    heading(ui, t, "Note");
    let (rect, _) = ui.allocate_exact_size(Vec2::new(WIDTH, 58.0), Sense::hover());
    ui.painter().rect(
        rect,
        t.round(7.0, rect.height()),
        field_fill(t),
        egui::Stroke::new(1.0, t.line),
        egui::StrokeKind::Inside,
    );
    let mut child =
        ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(Vec2::new(12.0, 7.0))));
    child.add(
        egui::TextEdit::multiline(&mut p.state.draft.note)
            .id_salt("bm-note")
            .frame(egui::Frame::NONE)
            .hint_text(RichText::new("Optional — what this is for").color(t.faint))
            .desired_rows(2)
            .desired_width(rect.width() - 24.0),
    );

    heading(ui, t, "Shortcut  ·  Ctrl+Alt+");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(4.0, 6.0);
        if chip(ui, t, "None", p.state.draft.shortcut.is_none()).clicked() {
            p.state.draft.shortcut = None;
        }
        for n in 1..=9u8 {
            let on = p.state.draft.shortcut == Some(n);
            let resp = chip(ui, t, &n.to_string(), on);
            let resp = match &owners[n as usize - 1] {
                Some(o) => {
                    ui.painter().circle_filled(
                        Pos2::new(resp.rect.right() - 5.0, resp.rect.top() + 5.0),
                        2.5,
                        t.warn,
                    );
                    resp.on_hover_text(format!(
                        "Ctrl+Alt+{n} — now used by \"{o}\"; picking it moves it here"
                    ))
                }
                None => resp.on_hover_text(format!("Ctrl+Alt+{n}")),
            };
            if resp.clicked() {
                p.state.draft.shortcut = Some(n);
            }
        }
    });

    ui.add_space(18.0);
    ui.horizontal(|ui| {
        if ghost_button(ui, t, Some(glyph::DELETE), "Remove", false)
            .on_hover_text("Remove this bookmark")
            .clicked()
        {
            close = Some(Close::Remove);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if primary_button(ui, t, glyph::CHECK, "Done").clicked() {
                close = Some(Close::Keep);
            }
        });
    });
    close
}

fn color_dot(ui: &mut Ui, t: &Theme, tag: Option<Tag>, on: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
    let c = rect.center();
    if on {
        ui.painter()
            .circle_stroke(c, 12.0, egui::Stroke::new(2.0, t.accent));
    } else if resp.hovered() {
        ui.painter().circle_filled(c, 12.5, t.hover);
    }
    match tag {
        Some(tag) => {
            ui.painter().circle_filled(c, 8.5, tag_color(tag));
        }
        None => {
            ui.painter()
                .circle_stroke(c, 8.0, egui::Stroke::new(1.2, t.muted));
            ui.painter().line_segment(
                [c + Vec2::new(-5.5, 5.5), c + Vec2::new(5.5, -5.5)],
                egui::Stroke::new(1.2, t.muted),
            );
        }
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}
