//! Accessible selection backgrounds, group rows and inline editors.

use super::{
    context::{ItemPaint, ListEnv},
    entry::{name_color, shown_name},
    geometry::ROW_PAD,
    menus::{Outcome, RowAction},
};
use crate::{
    fonts,
    theme::{self, glyph},
};
use egui::{FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2};

pub(super) fn row_ui(
    ui: &mut Ui,
    pos: usize,
    rect: Rect,
    h: f32,
    env: &mut ListEnv<'_>,
    out: &mut Outcome,
) {
    let s = env.s;
    let tab_id = env.tab_id;
    let pane = env.pane;
    let t = env.t;
    let settings = env.settings;
    let tags = env.tags;
    let git = env.git;
    let cmp = &env.cmp;
    let checkboxes = env.settings.checkboxes;
    let single = env.settings.click == crate::settings::ClickMode::Single;
    let any_selected = env.any_selected;
    let cursor = env.cursor;
    let details = env.geometry.details;
    let columns = env.geometry.columns;
    let one_line = env.geometry.one_line;
    let e = env.pane.entry(pos);
    if !e.display_name.is_ascii() {
        out.non_ascii.push_str(&e.display_name);
    }
    let resp = ui.interact(
        rect,
        Id::unique(("item", s, tab_id, pos)),
        Sense::click_and_drag(),
    );
    let selected = pane.is_selected(pos);
    crate::accessibility::set_node(
        ui,
        resp.id,
        egui::accesskit::Role::ListItem,
        format!(
            "{} {}",
            if e.is_dir { "Folder" } else { "File" },
            e.display_name
        ),
        Some(selected),
        None,
    );
    let hovered = resp.hovered();
    let painter = ui.painter();
    let rr = t.round(5.0, rect.height());
    if selected {
        theme::gloss_fill(painter, rect, rr, t.selected, t);
        if t.liquid.is_some() && (details || columns) {
            theme::glass_panel(painter, rect, rr, t, 0.0);
        } else if details {
            let inset = (h * 0.25).round();
            let bar = Rect::from_x_y_ranges(
                rect.left()..=rect.left() + 3.0,
                rect.top() + inset..=rect.bottom() - inset,
            );
            painter.rect_filled(bar, 2, t.accent);
        } else if !columns {
            painter.rect_stroke(
                rect,
                5,
                Stroke::new(1.0, t.accent.gamma_multiply(0.6)),
                StrokeKind::Inside,
            );
        }
    } else if hovered {
        theme::gloss_fill(painter, rect, rr, t.hover, t);
    }
    if cursor == Some(pos) {
        out.cursor_rect = Some(rect);
    }
    if cursor == Some(pos) && !selected {
        painter.rect_stroke(rect, 5, Stroke::new(1.0, t.faint), StrokeKind::Inside);
    }

    // Checkbox (Explorer's "Use check boxes to select items").
    let show_box = checkboxes && (hovered || selected || any_selected);
    let box_rect = if details {
        Rect::from_center_size(
            Pos2::new(rect.left() + ROW_PAD + 8.0, rect.center().y),
            Vec2::splat(16.0),
        )
    } else {
        Rect::from_min_size(rect.min + Vec2::new(6.0, 6.0), Vec2::splat(16.0))
    };
    if show_box {
        if selected {
            painter.rect_filled(box_rect, 3, t.accent);
            theme::paint_glyph(ui, box_rect.center(), glyph::CHECK, 10.0, t.on_accent());
        } else {
            painter.rect(
                box_rect,
                3,
                t.surface,
                Stroke::new(1.0, t.faint),
                StrokeKind::Inside,
            );
        }
    }
    let name = shown_name(e, settings);
    let gs = git.and_then(|g| g.status(&e.path));
    let cs = cmp.as_ref().and_then(|c| c.status(&e.path));
    let color = if gs == Some(crate::git::GitStatus::Ignored) {
        t.faint
    } else {
        name_color(e, settings, t)
    };
    let renaming = env.rename.as_ref().is_some_and(|r| r.path == e.path);
    let tagged = tags.of(&e.path);
    let item = ItemPaint {
        pos,
        box_rect,
        e,
        rect,
        h,
        name,
        color,
        renaming,
        selected,
        hovered,
        gs,
        cs,
        tagged: &tagged,
    };
    let name_layout = if details {
        super::details::paint(ui, env, &item)
    } else if one_line {
        super::grid::line(ui, env, &item)
    } else {
        super::grid::tile(ui, env, &item)
    };
    let name_rect = name_layout.name_rect;

    if single && hovered && !renaming {
        let g = theme::galley(
            ui,
            name,
            FontId::proportional(t.font),
            color,
            name_rect.width(),
        );
        if details || one_line {
            let y = rect.center().y + g.size().y / 2.0 - 1.0;
            ui.painter().hline(
                name_rect.left()..=name_rect.left() + g.size().x,
                y,
                Stroke::new(1.0, color),
            );
        }
    }
    if renaming && let Some(r) = env.rename.as_mut() {
        let edit_rect = if details || one_line {
            Rect::from_center_size(
                Pos2::new(name_rect.center().x, rect.center().y),
                Vec2::new(name_rect.width(), 26.0),
            )
        } else {
            Rect::from_min_size(name_rect.min, Vec2::new(name_rect.width(), 26.0))
        };
        let mut field = ui.new_child(UiBuilder::new().max_rect(edit_rect));
        out.rename = crate::ops_ui::rename_field(&mut field, r, Id::unique(("rename", s)));
    }

    // Tooltips: folder tips setting, or the full name when truncated.
    let resp = super::hints::tooltip(ui, resp, &item, name_layout, env, out);

    super::interaction::item(ui, resp, &item, env, out);
}

pub(super) fn group_header(
    ui: &mut Ui,
    g: usize,
    rect: Rect,
    env: &ListEnv<'_>,
    out: &mut Outcome,
) {
    let s = env.s;
    let tab_id = env.tab_id;
    let pane = env.pane;
    let t = env.t;

    let run = &pane.groups()[g];
    let resp = ui.interact(rect, Id::unique(("group", s, tab_id, g)), Sense::click());
    if resp.hovered() {
        theme::gloss_fill(ui.painter(), rect, 5.0, t.hover, t);
    }
    let font = FontId::new(t.label(), fonts::semibold());
    let g1 = theme::galley(ui, &run.label, font, t.text, rect.width() * 0.6);
    let gx = rect.left() + ROW_PAD;
    let gy = rect.center().y - g1.size().y / 2.0;
    let gw = g1.size().x;
    ui.painter().galley(Pos2::new(gx, gy), g1, t.text);
    let count = theme::galley(
        ui,
        &format!("{}", run.len),
        FontId::proportional(t.small()),
        t.muted,
        80.0,
    );
    let cx = gx + gw + 8.0;
    let cw = count.size().x;
    ui.painter().galley(
        Pos2::new(cx, rect.center().y - count.size().y / 2.0),
        count,
        t.muted,
    );
    ui.painter().hline(
        cx + cw + 10.0..=rect.right() - ROW_PAD,
        rect.center().y,
        Stroke::new(1.0, t.line),
    );
    if resp.on_hover_text("Click to select this group").clicked() {
        out.action = Some(RowAction::SelectRange(run.start, run.len));
    }
}
