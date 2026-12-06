use eframe::egui::{self, Color32, Pos2, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

use crate::theme::{self, Theme};

pub(crate) fn switch(ui: &mut Ui, t: &Theme, on: &mut bool) -> Response {
    paint_switch(ui, t, on, true)
}

pub(crate) fn plain_switch(ui: &mut Ui, on: &mut bool, t: &Theme) {
    let _ = paint_switch(ui, t, on, false);
}

fn paint_switch(ui: &mut Ui, t: &Theme, on: &mut bool, sheen: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(40.0, 20.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
    }
    let k = ui.ctx().animate_bool(resp.id, *on);
    let (fill, stroke) = if *on {
        (t.accent, Stroke::NONE)
    } else {
        (Color32::TRANSPARENT, Stroke::new(1.0, t.muted))
    };
    ui.painter()
        .rect(rect, 10, fill, stroke, StrokeKind::Inside);
    if sheen {
        theme::sheen(ui.painter(), rect, 10.0, t, 0.6, false);
    }
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, k);
    let knob = if *on { t.on_accent() } else { t.muted };
    ui.painter().circle_filled(
        Pos2::new(x, rect.center().y),
        if resp.hovered() { 6.0 } else { 5.0 },
        knob,
    );
    resp
}
