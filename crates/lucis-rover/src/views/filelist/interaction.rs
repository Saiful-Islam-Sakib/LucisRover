//! Selection, checkbox, activation, dragging and item-menu input.

use super::{
    context::{ItemPaint, ListEnv},
    geometry::ROW_PAD,
    menus::{Outcome, RowAction, item_menu},
};
use crate::commands::Cmd;
use egui::{Rect, Response, Ui};

pub(super) fn item(
    ui: &mut Ui,
    resp: Response,
    item: &ItemPaint<'_>,
    env: &ListEnv<'_>,
    out: &mut Outcome,
) {
    let tags = env.tags;
    let diff_pick = env.diff_pick;
    let dragging = env.dragging;
    let checkboxes = env.settings.checkboxes;
    let single = env.settings.click == crate::settings::ClickMode::Single;
    let details = env.geometry.details;
    let one_line = env.geometry.one_line;
    let ItemPaint {
        pos,
        box_rect,
        e,
        rect,
        renaming,
        ..
    } = *item;
    // The whole strip left of the icon toggles, so there's no dead gap
    // between the box and the icon in list views.
    let box_hit = if details {
        Rect::from_x_y_ranges(rect.left()..=rect.left() + ROW_PAD + 26.0, rect.y_range())
    } else if one_line {
        Rect::from_x_y_ranges(rect.left()..=rect.left() + 30.0, rect.y_range())
    } else {
        box_rect.expand(4.0)
    };
    let in_box = checkboxes
        && resp
            .interact_pointer_pos()
            .is_some_and(|p| box_hit.contains(p));
    if resp.double_clicked() && !single && !in_box {
        out.action = Some(RowAction::Activate(pos));
    } else if resp.middle_clicked() && e.is_dir {
        out.action = Some(RowAction::NewTab(pos));
    } else if resp.clicked() {
        let m = resp.ctx.input(|i| i.modifiers);
        out.action = Some(if in_box {
            RowAction::Toggle(pos)
        } else if single && !m.command && !m.shift {
            RowAction::Activate(pos)
        } else {
            RowAction::Click {
                pos,
                ctrl: m.command,
                shift: m.shift,
            }
        });
    } else if resp.secondary_clicked() {
        out.action = Some(RowAction::Secondary(pos));
    }
    if resp.drag_started() && !renaming && !in_box {
        out.drag_start = Some(pos);
    }
    if let Some(dragged) = dragging
        && e.is_dir
        && !dragged.contains(&e.path)
    {
        crate::dragdrop::target(ui, rect, &e.path, &mut out.drop);
    }
    if resp.secondary_clicked() && crate::keyhook::shift_held() {
        out.menu = Some(Some(Cmd::ShellMenu));
    } else {
        resp.context_menu(|ui| {
            item_menu(
                ui,
                e,
                &mut out.menu,
                tags,
                &mut out.tag,
                &mut out.plugin,
                diff_pick,
            );
        });
    }
}
