//! The drive-health window (SMART details) opened from a disk in the Storage window. Without
//! admin rights it shows what the drive reports through the storage stack (the full NVMe health
//! log, or at least the temperature); "Read more" asks the elevated helper for Windows'
//! reliability counters, which cover SATA and SAS drives too.

use eframe::egui::{self, Color32, RichText};
use lucis_rover_storage::{ReadIssueKind, smart::Level};

pub(crate) use super::workers::Health;

fn level_color(level: Level, normal: Color32) -> Color32 {
    match level {
        Level::Normal => normal,
        Level::Warning => Color32::from_rgb(230, 170, 40),
        Level::Bad => Color32::from_rgb(220, 70, 60),
    }
}

pub(super) enum Action {
    Close,
    Refresh,
    ReadMore,
}

pub(super) fn show(ctx: &egui::Context, health: &Health) -> Option<Action> {
    let Some(v) = &health.window else {
        return None;
    };
    let mut read_more = false;
    let mut refresh = false;
    let open = crate::ui::widgets::tool_window(
        ctx,
        "drive-health",
        "Drive health",
        [460.0, 420.0],
        [360.0, 240.0],
        None,
        |ui| {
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
                ui.label("No drive-health metrics were returned.");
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
            for issue in &v.diagnostics {
                ui.add_space(4.0);
                let text = RichText::new(issue.to_string());
                ui.label(if issue.kind == ReadIssueKind::Unsupported {
                    text.weak()
                } else {
                    text.color(ui.visuals().error_fg_color)
                });
            }
            if let Some(e) = &v.error {
                ui.add_space(4.0);
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if v.admin_loading {
                    ui.spinner();
                    ui.label("Reading Windows' counters…");
                } else if !v.admin_done
                    && ui
                        .add_enabled(
                            !health.administrator_running(),
                            crate::ui::widgets::icon_text(crate::theme::glyph::INFO, "Read more (administrator)…"),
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
                if crate::ui::widgets::ghost_button(ui, &crate::theme::Theme::get(ui.ctx()), Some(crate::theme::glyph::REFRESH), "Refresh", false).clicked() {
                    refresh = true;
                }
            });
        },
    );

    if !open {
        Some(Action::Close)
    } else if refresh {
        Some(Action::Refresh)
    } else if read_more {
        Some(Action::ReadMore)
    } else {
        None
    }
}
