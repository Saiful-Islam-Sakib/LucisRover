//! The Activity button in the toolbar and the panel under it.

use crate::{
    app::App,
    jobs::Phase,
    theme::{self, Theme, glyph},
    ui::widgets::{Severity, progress_bar, progress_row},
};
use eframe::egui::{self, Align2, RichText, Ui, vec2};

const WIDTH: f32 = 400.0;

impl App {
    /// The toolbar button: a count badge while work runs; a click opens the panel.
    pub(crate) fn activity_button(&mut self, ui: &mut Ui) -> egui::Response {
        let t = Theme::get(ui.ctx());
        let work = self.work_status();
        let count = work.labels().len() + self.features.ops.active().count();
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

    /// Activity's own window: running work (transfers with progress, Pause and Cancel), then the
    /// work that ended since it was last cleared. A real OS window, so it moves, resizes and
    /// never covers the file list; Escape or its close button closes it.
    pub(crate) fn activity_panel(&mut self, ctx: &egui::Context) {
        if !self.features.activity.open {
            return;
        }
        let t = Theme::get(ctx);
        // First opened under the toolbar button; after that the user moves it.
        let window = ctx
            .input(|i| i.viewport().inner_rect)
            .unwrap_or(egui::Rect::ZERO);
        let anchor = self.features.activity.anchor.unwrap_or(egui::Rect::ZERO);
        let under_button = egui::pos2(
            window.left() + (anchor.right() - WIDTH).max(8.0),
            window.top() + anchor.bottom() + 6.0,
        );
        self.features.activity.open = crate::ui::widgets::tool_window(
            ctx,
            "activity",
            "Activity - Lucis Rover",
            [WIDTH, 460.0],
            [300.0, 200.0],
            Some(under_button),
            |ui| self.activity_contents(ui, &t),
        );
    }

    fn activity_contents(&mut self, ui: &mut Ui, t: &Theme) {
        let labels = self.work_status().labels();
        let mut clear = false;
        let running = labels.len() + self.features.ops.active().count();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Activity")
                    .size(15.0)
                    .family(crate::ui::fonts::semibold())
                    .color(t.text),
            );
            if running > 0 {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let s = if running == 1 { "" } else { "s" };
                    ui.label(
                        RichText::new(format!("{running} task{s} running"))
                            .small()
                            .color(t.muted),
                    );
                });
            }
        });
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .max_height(ui.available_height() - 40.0)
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
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(job.title()).color(t.text));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Cancel").clicked() {
                                job.cancel();
                            }
                            if job.phase == Phase::Running
                                && ui
                                    .small_button(if paused { "Resume" } else { "Pause" })
                                    .clicked()
                            {
                                job.control.set_paused(!paused);
                            }
                        });
                    });
                    progress_bar(ui, fraction);
                    let detail = match (job.phase, fraction) {
                        (Phase::Queued, _) => "Waiting in the queue".to_owned(),
                        (_, _) if paused => "Paused".to_owned(),
                        (_, Some(f)) => format!("{:.0}%", f * 100.0),
                        (_, None) => "Preparing".to_owned(),
                    };
                    ui.label(RichText::new(detail).small().color(t.muted));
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
                            ui.add(egui::Label::new(RichText::new(&row.text).color(text)).wrap());
                        });
                    }
                }
            });
        if !self.features.activity.ended.is_empty() {
            ui.add_space(6.0);
            clear = ui.button("Clear ended").clicked();
        }
        if clear {
            self.features.activity.ended.clear();
        }
    }
}
