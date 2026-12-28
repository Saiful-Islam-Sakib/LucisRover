//! The Activity button in the toolbar and the panel under it.

use crate::{
    app::App,
    jobs::Phase,
    theme::{self, Theme, glyph},
    ui::widgets::{Severity, progress_bar, progress_row},
};
use eframe::egui::{self, Align2, RichText, Ui, vec2};

const WIDTH: f32 = 380.0;

impl App {
    /// The toolbar button: a count badge while work runs; a click opens the panel.
    pub(crate) fn activity_button(&mut self, ui: &mut Ui) -> egui::Response {
        let t = Theme::get(ui.ctx());
        let work = self.work_status();
        let count = work.activity_labels().len() + self.features.ops.active().count();
        let label = match count {
            0 => "Activity: nothing running".to_owned(),
            1 => "Activity: 1 task running".to_owned(),
            n => format!("Activity: {n} tasks running"),
        };
        let resp = theme::icon_button(ui, glyph::SYNC, true)
            .on_hover_text(&label)
            .accessible_name(&label);
        if count > 0 {
            let c = resp.rect.right_top() + vec2(-7.0, 8.0);
            let text = if count > 9 {
                "9+".to_owned()
            } else {
                count.to_string()
            };
            ui.painter().circle_filled(c, 7.0, t.accent);
            ui.painter().text(
                c,
                Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(10.0),
                t.on_accent(),
            );
        }
        self.features.activity.anchor = Some(resp.rect);
        if resp.clicked() {
            self.features.activity.open = !self.features.activity.open;
        }
        resp
    }

    /// The panel listing running work (transfers with progress, Pause and Cancel), then the
    /// work that ended since it was last cleared.
    pub(crate) fn activity_panel(&mut self, ctx: &egui::Context) {
        if !self.features.activity.open {
            return;
        }
        let t = Theme::get(ctx);
        let screen = ctx.content_rect();
        let anchor = self
            .features
            .activity
            .anchor
            .unwrap_or_else(|| egui::Rect::from_min_size(screen.right_top(), egui::Vec2::ZERO));
        let x = (anchor.right() - WIDTH).clamp(
            screen.left() + 8.0,
            (screen.right() - WIDTH - 8.0).max(screen.left()),
        );
        let top = anchor.bottom() + 6.0;
        // The list uses the room below the button, so it scrolls only when work really overflows.
        let list_height = (screen.bottom() - top - 120.0).max(160.0);
        let labels = self.work_status().activity_labels();
        let mut clear = false;
        let area = egui::Area::new(egui::Id::unique("activity-panel"))
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(x, top))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style())
                    .fill(t.glass_fill().to_opaque())
                    .inner_margin(egui::Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(WIDTH - 28.0);
                        let running = labels.len() + self.features.ops.active().count();
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Activity")
                                    .size(15.0)
                                    .family(crate::ui::fonts::semibold())
                                    .color(t.text),
                            );
                            if running > 0 {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let s = if running == 1 { "" } else { "s" };
                                        ui.label(
                                            RichText::new(format!("{running} task{s} running"))
                                                .small()
                                                .color(t.muted),
                                        );
                                    },
                                );
                            }
                        });
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical()
                            .max_height(list_height)
                            .show(ui, |ui| {
                                for job in self.features.ops.jobs.iter_mut() {
                                    if job.phase == Phase::Review {
                                        continue;
                                    }
                                    ui.separator();
                                    let p = &job.progress;
                                    let fraction = if p.bytes_total > 0 {
                                        Some(p.bytes_done as f32 / p.bytes_total as f32)
                                    } else if p.steps_total > 0 {
                                        Some(p.steps_done as f32 / p.steps_total as f32)
                                    } else {
                                        None
                                    };
                                    let paused = job.control.is_paused();
                                    // The title wraps on its own line; status and buttons go below.
                                    ui.add(
                                        egui::Label::new(RichText::new(job.title()).color(t.text))
                                            .wrap(),
                                    );
                                    progress_bar(ui, fraction);
                                    let detail = match (job.phase, fraction) {
                                        (Phase::Queued, _) => "Waiting in the queue".to_owned(),
                                        (_, _) if paused => "Paused".to_owned(),
                                        (_, Some(f)) => {
                                            crate::features::jobs::view::progress_text(job, f)
                                        }
                                        (_, None) => "Preparing".to_owned(),
                                    };
                                    // Left to right only: a right-aligned layout here widens the list.
                                    ui.horizontal(|ui| {
                                        let (g, tip) = if paused {
                                            (glyph::PLAY, "Resume")
                                        } else {
                                            (glyph::PAUSE, "Pause")
                                        };
                                        if job.phase == Phase::Running
                                            && theme::icon_button_sized(ui, g, true, 26.0, 12.0)
                                                .on_hover_text(tip)
                                                .clicked()
                                        {
                                            job.control.set_paused(!paused);
                                        }
                                        if theme::icon_button_sized(
                                            ui,
                                            glyph::CLOSE,
                                            true,
                                            26.0,
                                            11.0,
                                        )
                                        .on_hover_text("Cancel")
                                        .clicked()
                                        {
                                            job.cancel();
                                        }
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(detail).small().color(t.muted),
                                            )
                                            .wrap(),
                                        );
                                    });
                                }
                                for label in &labels {
                                    ui.separator();
                                    progress_row(ui, label, None, "");
                                }
                                if running == 0 {
                                    ui.separator();
                                    ui.label(RichText::new("Nothing is running.").color(t.muted));
                                }
                                let ended = &self.features.activity.ended;
                                if !ended.is_empty() {
                                    ui.separator();
                                    for row in ended {
                                        let (icon, color, text) = match row.severity {
                                            Severity::Error => (glyph::CLOSE, t.danger, t.text),
                                            Severity::Warning => (glyph::WARNING, t.warn, t.text),
                                            Severity::Success => (glyph::CHECK, t.success, t.muted),
                                            Severity::Info => (glyph::CHECK, t.muted, t.muted),
                                        };
                                        ui.horizontal(|ui| {
                                            theme::paint_glyph(
                                                ui,
                                                ui.cursor().left_center() + vec2(8.0, 0.0),
                                                icon,
                                                12.0,
                                                color,
                                            );
                                            ui.add_space(20.0);
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&row.text).color(text),
                                                )
                                                .wrap(),
                                            );
                                        });
                                    }
                                }
                            });
                        if !self.features.activity.ended.is_empty() {
                            ui.add_space(6.0);
                            clear = ui
                                .add(crate::ui::widgets::icon_text(
                                    crate::theme::glyph::CLEAR,
                                    "Clear ended",
                                ))
                                .clicked();
                        }
                    });
            });
        if clear {
            self.features.activity.ended.clear();
        }
        let outside = ctx.input(|i| i.pointer.any_pressed())
            && ctx
                .pointer_interact_pos()
                .is_some_and(|p| !area.response.rect.contains(p) && !anchor.contains(p));
        if outside || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.features.activity.open = false;
        }
    }
}
