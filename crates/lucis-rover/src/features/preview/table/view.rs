use egui::RichText;

use super::state::{Session, Total, grouped};
use crate::services::{preview::table::PAGE_SIZES, wake::Wake};

const FOOTER: f32 = 34.0;

pub(in crate::features::preview) fn show(ui: &mut egui::Ui, session: &mut Session) {
    let wake = crate::ui::repaint::wake(ui.ctx());
    session.poll();
    if session.busy() {
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_millis(200));
    }
    ui.horizontal(|ui| {
        ui.selectable_value(&mut session.raw, false, "Table");
        ui.selectable_value(&mut session.raw, true, "Raw text");
        ui.label(
            RichText::new(format!("{}-separated", session.delimiter()))
                .small()
                .weak(),
        );
        if session.loading_page() {
            ui.spinner();
        }
    });
    if let Some(error) = &session.error {
        crate::ui::widgets::error_text(ui, egui::Color32::LIGHT_RED, error);
    }
    let height = (ui.available_height() - FOOTER).max(60.0);
    egui::ScrollArea::both()
        .id_salt(("quick-look-table", session.page.first, session.raw))
        .max_height(height)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if session.page.rows.is_empty() {
                ui.label(RichText::new("No rows").weak());
            } else if session.raw {
                let mut text = session.page.raw.as_str();
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .font(egui::TextStyle::Monospace)
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
                if session.page.raw_truncated {
                    ui.label(
                        RichText::new("Raw text for this page is cut off at 2 MiB.")
                            .small()
                            .weak(),
                    );
                }
            } else {
                grid(ui, session);
            }
        });
    ui.separator();
    footer(ui, session, &wake);
}

fn grid(ui: &mut egui::Ui, session: &Session) {
    let page = &session.page;
    egui::Grid::new("quick-look-table-grid")
        .striped(true)
        .min_col_width(40.0)
        .max_col_width(300.0)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            ui.label(RichText::new("#").weak());
            for column in 1..=page.columns {
                ui.label(RichText::new(format!("Column {column}")).strong());
            }
            ui.end_row();
            for (i, row) in page.rows.iter().enumerate() {
                ui.label(RichText::new(grouped(page.first + i as u64 + 1)).weak());
                for cell in row {
                    ui.label(cell.as_str());
                }
                ui.end_row();
            }
        });
}

fn footer(ui: &mut egui::Ui, session: &mut Session, wake: &Wake) {
    let index = session.index();
    let pages = session.pages();
    let shown = session.page.rows.len() as u64;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(index > 0, egui::Button::new("First"))
            .clicked()
        {
            session.go(0, wake);
        }
        if ui
            .add_enabled(index > 0, egui::Button::new("Previous"))
            .clicked()
        {
            session.go(index - 1, wake);
        }
        if ui
            .add_enabled(session.has_next(), egui::Button::new("Next"))
            .clicked()
        {
            session.go(index + 1, wake);
        }
        if ui
            .add_enabled(
                pages.is_some_and(|p| index + 1 < p),
                egui::Button::new("Last"),
            )
            .clicked()
            && let Some(pages) = pages
        {
            session.go(pages - 1, wake);
        }
        let rows = if shown == 0 {
            "No rows".to_owned()
        } else {
            format!(
                "Rows {}–{}",
                grouped(session.page.first + 1),
                grouped(session.page.first + shown)
            )
        };
        let summary = match session.total() {
            Total::Counting(so_far) => {
                format!("{rows} · Counting… {} rows so far", grouped(so_far))
            }
            Total::Known {
                rows: total,
                approximate,
            } => format!(
                "{rows} of {}{} · Page {} of {}",
                if approximate { "about " } else { "" },
                grouped(total),
                grouped(index + 1),
                grouped(pages.unwrap_or(1)),
            ),
            Total::Failed(error) => format!("{rows} · Couldn't count rows: {error}"),
        };
        ui.label(summary);
        if let Some(pages) = pages.filter(|p| *p > 1) {
            let mut target = index + 1;
            let jump = ui
                .add(
                    egui::DragValue::new(&mut target)
                        .range(1..=pages)
                        .prefix("Go to page "),
                )
                .on_hover_text("Drag or type a page number");
            if jump.changed() {
                session.go(target - 1, wake);
            }
        }
        let mut size = session.size;
        egui::ComboBox::from_id_salt("quick-look-table-rows")
            .selected_text(format!("{size} rows"))
            .show_ui(ui, |ui| {
                for option in PAGE_SIZES {
                    ui.selectable_value(&mut size, option, format!("{option} rows"));
                }
            })
            .response
            .on_hover_text("Rows per page");
        session.resize(size, wake);
    });
}
