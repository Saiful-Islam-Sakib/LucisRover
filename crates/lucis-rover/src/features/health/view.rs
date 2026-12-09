//! The drive-health window (SMART details) opened from a disk in the Storage window. Without
//! admin rights it shows what the drive reports through the storage stack (the full NVMe health
//! log, or at least the temperature); "Read more" asks the elevated helper for Windows'
//! reliability counters, which cover SATA and SAS drives too.

use eframe::egui::{self, Color32, RichText};
use lucis_rover_storage::smart::Level;

use crate::app::App;

pub(crate) use super::workers::Health;

fn level_color(level: Level, normal: Color32) -> Color32 {
    match level {
        Level::Normal => normal,
        Level::Warning => Color32::from_rgb(230, 170, 40),
        Level::Bad => Color32::from_rgb(220, 70, 60),
    }
}

impl App {
    pub(crate) fn drive_health_window(&mut self, ctx: &egui::Context) {
        let Some(v) = &self.features.drive_health.window else {
            return;
        };
        let mut open = true;
        let mut read_more = false;
        let mut refresh = false;
        egui::Window::new("Drive health")
            .id(egui::Id::unique("drive-health"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(420.0)
            .show(ctx, |ui| {
                let normal = ui.visuals().text_color();
                ui.label(RichText::new(&v.title).weak());
                ui.add_space(4.0);
                if v.loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Asking the drive…");
                    });
                    return;
                }
                if v.report.is_empty() {
                    ui.label(if v.error.is_some() {
                        "No drive-health details were returned."
                    } else {
                        "This drive doesn't share health details without administrator rights."
                    });
                } else {
                    let (text, level) = v.report.verdict();
                    ui.label(
                        RichText::new(text)
                            .strong()
                            .color(level_color(level, normal)),
                    );
                    ui.add_space(6.0);
                    egui::Grid::new("health-rows")
                        .num_columns(2)
                        .striped(true)
                        .spacing([18.0, 4.0])
                        .show(ui, |ui| {
                            for row in v.report.rows() {
                                ui.label(RichText::new(row.label).weak());
                                ui.label(
                                    RichText::new(row.value).color(level_color(row.level, normal)),
                                );
                                ui.end_row();
                            }
                        });
                }
                if let Some(e) = &v.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if v.admin_loading {
                        ui.spinner();
                        ui.label("Reading Windows' counters…");
                    } else if !v.admin_done
                        && ui
                            .add_enabled(
                                !self.features.drive_health.administrator_running(),
                                egui::Button::new("Read more (administrator)…"),
                            )
                            .on_hover_text(
                                "Error and cycle counters from Windows. Read-only; Windows asks \
                                 for permission.",
                            )
                            .on_disabled_hover_text(
                                "Wait for the previous administrator health request to finish, including any open Windows permission prompt.",
                            )
                            .clicked()
                    {
                        read_more = true;
                    }
                    if ui.button("⟳ Refresh").clicked() {
                        refresh = true;
                    }
                });
            });
        if !open {
            self.features.drive_health.close_window();
        } else if refresh {
            if let Err(error) = self
                .features
                .drive_health
                .refresh(&crate::ui::repaint::wake(ctx))
            {
                self.notify(error);
            }
        } else if read_more {
            self.read_admin_health();
        }
    }
}
