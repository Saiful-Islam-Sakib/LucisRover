//! The drive-health window (SMART details) opened from a disk in the Storage window. Without
//! admin rights it shows what the drive reports through the storage stack (the full NVMe health
//! log, or at least the temperature); "Read more" asks the elevated helper for Windows'
//! reliability counters, which cover SATA and SAS drives too.

use std::thread;

use eframe::egui::{self, Color32, RichText};
use lucis_rover_storage::{
    helper::{HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest},
    smart::{Level, SmartReport},
};

use crate::app::{App, Msg};

pub(crate) struct HealthView {
    disk: u32,
    title: String,
    report: SmartReport,
    loading: bool,
    admin_loading: bool,
    admin_done: bool,
    error: Option<String>,
}

fn level_color(level: Level, normal: Color32) -> Color32 {
    match level {
        Level::Normal => normal,
        Level::Warning => Color32::from_rgb(230, 170, 40),
        Level::Bad => Color32::from_rgb(220, 70, 60),
    }
}

impl App {
    pub(crate) fn open_drive_health(&mut self, disk: u32, title: String) {
        self.drive_health = Some(HealthView {
            disk,
            title,
            report: SmartReport::default(),
            loading: true,
            admin_loading: false,
            admin_done: false,
            error: None,
        });
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let report = crate::winstorage::drive_health(disk);
            if tx.send(Msg::DriveHealth(disk, Ok(report), false)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    fn read_admin_health(&mut self) {
        let Some(v) = &mut self.drive_health else {
            return;
        };
        v.admin_loading = true;
        v.error = None;
        let disk = v.disk;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = crate::winhelper::perform(HelperRequest {
                version: HELPER_PROTOCOL_VERSION,
                action: HelperAction::ReadDriveHealth { disk_number: disk },
            })
            .and_then(|json| {
                serde_json::from_str::<SmartReport>(&json)
                    .map_err(|_| "The helper sent an unreadable answer.".to_owned())
            });
            if tx.send(Msg::DriveHealth(disk, result, true)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn drive_health_loaded(
        &mut self,
        disk: u32,
        result: Result<SmartReport, String>,
        admin: bool,
    ) {
        let Some(v) = &mut self.drive_health else {
            return;
        };
        if v.disk != disk {
            return;
        }
        if admin {
            v.admin_loading = false;
        } else {
            v.loading = false;
        }
        match result {
            Ok(report) => {
                // What the drive itself reports wins over Windows' summary.
                v.report.merge(&report);
                v.admin_done |= admin;
            }
            Err(e) => v.error = Some(e),
        }
    }

    pub(crate) fn drive_health_window(&mut self, ctx: &egui::Context) {
        let Some(v) = &self.drive_health else {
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
                    ui.label(
                        "This drive doesn't share health details without administrator rights.",
                    );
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
                            .button("Read more (administrator)…")
                            .on_hover_text(
                                "Error and cycle counters from Windows. Read-only; Windows asks \
                                 for permission.",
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
            self.drive_health = None;
        } else if refresh {
            let (disk, title) = (v.disk, v.title.clone());
            let admin = v.admin_done;
            self.open_drive_health(disk, title);
            if admin {
                self.read_admin_health();
            }
        } else if read_more {
            self.read_admin_health();
        }
    }
}
