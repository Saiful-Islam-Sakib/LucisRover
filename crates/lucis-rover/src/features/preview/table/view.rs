use std::time::{Duration, Instant};

use egui::RichText;

use super::state::{Session, Total, grouped};
use crate::services::{
    preview::table::{MAX_RAW, PAGE_SIZES},
    wake::Wake,
};

const FOOTER: f32 = 34.0;
const COPIED_FOR: Duration = Duration::from_millis(1500);

pub(in crate::features::preview) fn show(ui: &mut egui::Ui, session: &mut Session) {
    let wake = crate::ui::repaint::wake(ui.ctx());
    session.poll();
    if session.busy() {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    toolbar(ui, session);
    if let Some(error) = &session.error {
        crate::ui::widgets::error_text(ui, egui::Color32::LIGHT_RED, error);
    }
    if session.raw && session.page.raw_truncated {
        ui.colored_label(ui.visuals().warn_fg_color, truncation(session));
    }
    let height = (ui.available_height() - FOOTER).max(60.0);
    let area = egui::ScrollArea::both()
        .id_salt(("quick-look-table", session.page.first, session.raw))
        .max_height(height)
        .auto_shrink([false, false]);
    if session.page.rows.is_empty() {
        area.show(ui, |ui| ui.label(RichText::new("No rows").weak()));
    } else if session.raw {
        raw(ui, area, session);
    } else {
        area.show(ui, |ui| grid(ui, session));
    }
    ui.separator();
    footer(ui, session, &wake);
}

fn toolbar(ui: &mut egui::Ui, session: &mut Session) {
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
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let copied = session.copied.is_some_and(|at| at.elapsed() < COPIED_FOR);

            let copy = ui
                .add_enabled(!session.page.raw.is_empty(), egui::Button::new("Copy page"))
                .on_hover_text("Copy this page's rows as they appear in the file");
            if copy.clicked() {
                ui.ctx().copy_text(session.page.raw.clone());
                session.copied = Some(Instant::now());
                ui.ctx().request_repaint_after(COPIED_FOR);
            }
            if copied {
                ui.label(RichText::new("Copied").small().weak());
            }
        });
    });
}

fn truncation(session: &Session) -> String {
    let page = &session.page;
    let first = page.first + 1;
    if page.raw_rows <= 1 && page.rows.len() <= 1 {
        format!(
            "Row {} is longer than {} MiB; raw text shows its beginning.",
            grouped(first),
            MAX_RAW / (1024 * 1024)
        )
    } else {
        format!(
            "This page is over {} MiB; raw text shows rows {}–{} of {}–{}.",
            MAX_RAW / (1024 * 1024),
            grouped(first),
            grouped(first + page.raw_rows.max(1) as u64 - 1),
            grouped(first),
            grouped(first + page.rows.len() as u64 - 1),
        )
    }
}

/// Monospace lines with a row-number column; only visible lines are laid out.
fn raw(ui: &mut egui::Ui, area: egui::ScrollArea, session: &Session) {
    let lines = &session.page.lines;
    let digits = grouped(session.page.first + session.page.rows.len() as u64)
        .chars()
        .count();
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let (weak, strong) = (ui.visuals().weak_text_color(), ui.visuals().text_color());
    let previous = std::mem::replace(&mut ui.spacing_mut().item_spacing.y, 0.0);
    area.show_rows(ui, height, lines.len(), |ui, range| {
        for (number, text) in &lines[range] {
            let gutter = number.map(grouped).unwrap_or_default();
            let mut job = egui::text::LayoutJob::default();
            let format = |color| egui::TextFormat::simple(font.clone(), color);
            job.append(&format!("{gutter:>digits$} │ "), 0.0, format(weak));
            job.append(text, 0.0, format(strong));
            job.wrap.max_width = f32::INFINITY;
            ui.add(egui::Label::new(job).extend());
        }
    });
    ui.spacing_mut().item_spacing.y = previous;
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
        page_box(ui, session, wake);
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
                "{rows} of {}{}",
                if approximate { "about " } else { "" },
                grouped(total),
            ),
            Total::Failed(error) => format!("{rows} · Couldn't count rows: {error}"),
        };
        ui.label(summary);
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

/// "Page [n] of N": type a number and press Enter. While counting, N is the furthest page
/// reached so far and is shown as "N+".
fn page_box(ui: &mut egui::Ui, session: &mut Session, wake: &Wake) {
    ui.label("Page");
    let digits = session
        .page_input
        .len()
        .max(grouped(session.reachable()).len()) as f32;
    let width = ui.fonts_mut(|f| f.glyph_width(&egui::TextStyle::Body.resolve(ui.style()), '0'))
        * digits
        + 16.0;
    let edit = ui
        .add(
            egui::TextEdit::singleline(&mut session.page_input)
                .desired_width(width.max(56.0))
                .align(egui::Align2::CENTER_CENTER),
        )
        .on_hover_text("Type a page number and press Enter");
    if edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        let typed = session.page_input.trim().replace(',', "").parse::<u64>();
        if let Ok(page) = typed
            && page >= 1
        {
            session.go(page - 1, wake);
        }
    }
    if !edit.has_focus() {
        let current = (session.index() + 1).to_string();
        if session.page_input != current {
            session.page_input = current;
        }
    }
    let of = match session.pages() {
        Some(pages) => format!("of {}", grouped(pages)),
        None => format!("of {}+", grouped(session.reachable())),
    };
    ui.label(of);
}
