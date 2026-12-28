use std::time::{Duration, Instant};

use egui::RichText;

use super::state::{Session, Total, grouped};
use crate::services::{
    preview::table::{MAX_RAW, PAGE_SIZES},
    wake::Wake,
};
use crate::settings::TableLayout;

const FOOTER: f32 = 34.0;
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// Draws the table; returns the layout to remember for this file when the user changed it.
pub(in crate::features::preview) fn show(
    ui: &mut egui::Ui,
    session: &mut Session,
    remembered: Option<&TableLayout>,
) -> Option<TableLayout> {
    if !session.layout_loaded {
        session.layout_loaded = true;
        if let Some(layout) = remembered {
            session.layout = layout.clone();
        }
    }
    let wake = crate::ui::repaint::wake(ui.ctx());
    session.poll();
    if session.busy() {
        ui.ctx().request_repaint_after(Duration::from_millis(200));
    }
    toolbar(ui, session);
    if let Some(error) = &session.error {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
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
        grid(ui, area, session);
    }
    ui.separator();
    footer(ui, session, &wake);
    std::mem::take(&mut session.layout_changed).then(|| session.layout.clone())
}

fn toolbar(ui: &mut egui::Ui, session: &mut Session) {
    ui.horizontal(|ui| {
        ui.selectable_value(&mut session.raw, false, "Table");
        ui.selectable_value(&mut session.raw, true, "Raw text");
        if !session.raw
            && ui
                .checkbox(&mut session.layout.header, "First row is header")
                .on_hover_text("Use the file's first row as column names")
                .changed()
        {
            session.layout_changed = true;
        }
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
                .add_enabled(
                    !session.page.raw.is_empty(),
                    crate::ui::widgets::icon_text(crate::theme::glyph::COPY, "Copy page"),
                )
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

const MIN_COL: f32 = 30.0;
const MAX_FIT: f32 = 400.0;
const PAD: f32 = 8.0;

/// Width that fits a column's widest cell on this page, header included.
fn fit_width(
    ui: &egui::Ui,
    font: &egui::FontId,
    header: &str,
    rows: &[Vec<String>],
    column: usize,
) -> f32 {
    let measure = |text: &str| {
        crate::theme::galley(ui, text, font.clone(), egui::Color32::WHITE, f32::INFINITY)
            .size()
            .x
    };
    let widest = rows
        .iter()
        .take(200)
        .filter_map(|row| row.get(column))
        .map(|cell| measure(cell))
        .fold(measure(header), f32::max);
    (widest + 2.0 * PAD).clamp(MIN_COL + 20.0, MAX_FIT)
}

/// Rows as a virtual table: a sticky header with drag-to-resize edges (double-click fits) and
/// only the visible rows painted.
fn grid(ui: &mut egui::Ui, area: egui::ScrollArea, session: &mut Session) {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 8.0;
    let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let stripe = ui.visuals().faint_bg_color;
    let header_bg = ui.visuals().extreme_bg_color;
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    let columns = session.page.columns;
    let header_row = session.header_row.clone().filter(|_| session.layout.header);
    let names: Vec<String> = (0..columns)
        .map(|c| match &header_row {
            Some(row) => row.get(c).cloned().unwrap_or_default(),
            None => format!("Column {}", c + 1),
        })
        .collect();
    // The header row is not data when it names the columns.
    let skip = usize::from(header_row.is_some() && session.page.first == 0);
    let first = session.page.first;
    if session.layout.widths.len() < columns {
        let measured: Vec<f32> = (session.layout.widths.len()..columns)
            .map(|c| fit_width(ui, &font, &names[c], &session.page.rows, c).min(300.0))
            .collect();
        session.layout.widths.extend(measured);
    }
    let gutter = {
        let digits = grouped(first + session.page.rows.len() as u64);
        crate::theme::galley(ui, &digits, font.clone(), weak, f32::INFINITY)
            .size()
            .x
            + 2.0 * PAD
    };
    let rows = &session.page.rows[skip.min(session.page.rows.len())..];
    let widths = session.layout.widths.clone();
    let total_w = gutter + widths.iter().take(columns).sum::<f32>();
    let mut resized: Option<(usize, f32)> = None;
    let mut fit: Option<usize> = None;
    let mut copy: Option<String> = None;
    area.show_viewport(ui, |ui, viewport| {
        ui.set_min_size(egui::vec2(total_w, row_h * (rows.len() + 1) as f32));
        let origin = ui.max_rect().min;
        let first_row = ((viewport.top() / row_h).floor() as usize)
            .saturating_sub(1)
            .min(rows.len());
        let last_row = ((viewport.bottom() / row_h).ceil() as usize).min(rows.len());
        let x_of = |c: usize| origin.x + gutter + widths[..c].iter().sum::<f32>();
        for (i, row) in rows.iter().enumerate().take(last_row).skip(first_row) {
            let y = origin.y + row_h * (i + 1) as f32;
            let rect =
                egui::Rect::from_min_size(egui::pos2(origin.x, y), egui::vec2(total_w, row_h));
            if i % 2 == 1 {
                ui.painter().rect_filled(rect, 0, stripe);
            }
            let number = grouped(first + (i + skip) as u64 + 1);
            let r = egui::Rect::from_min_size(rect.min, egui::vec2(gutter - PAD, row_h));
            crate::theme::paint_text(ui, r, &number, font.clone(), weak, true);
            let mut clipped = Vec::new();
            for (c, cell) in row.iter().enumerate().take(columns) {
                let r =
                    egui::Rect::from_x_y_ranges(x_of(c) + PAD..=x_of(c + 1) - PAD, rect.y_range());
                // Rows are one line high; a line break inside a cell shows as a space.
                let shown = cell.replace("\r\n", " ").replace(['\n', '\r'], " ");
                if crate::theme::paint_text(ui, r, &shown, font.clone(), text, false)
                    || shown != *cell
                {
                    clipped.push(c);
                }
            }
            let resp = ui.interact(
                rect,
                ui.scope_id().with(("table-row", i)),
                egui::Sense::click(),
            );
            let pointer_column =
                |p: egui::Pos2| (0..columns).find(|&c| p.x >= x_of(c) && p.x < x_of(c + 1));
            if let Some(c) = resp
                .hover_pos()
                .and_then(pointer_column)
                .filter(|c| clipped.contains(c))
                && let Some(cell) = row.get(c)
            {
                resp.clone().on_hover_text_at_pointer(cell.as_str());
            }
            resp.context_menu(|ui| {
                let pointer = ui.ctx().input(|i| i.pointer.interact_pos());
                let column = pointer
                    .and_then(|p| (0..columns).find(|&c| p.x >= x_of(c) && p.x < x_of(c + 1)));
                if let Some(cell) = column.and_then(|c| row.get(c))
                    && ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::COPY,
                            "Copy cell",
                        ))
                        .clicked()
                {
                    copy = Some(cell.clone());
                    ui.close();
                }
                if ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::COPY,
                        "Copy row",
                    ))
                    .clicked()
                {
                    copy = Some(row.join("\t"));
                    ui.close();
                }
            });
        }
        // Sticky header, painted last so it covers rows scrolled beneath it.
        let top = origin.y + viewport.top();
        let header =
            egui::Rect::from_min_size(egui::pos2(origin.x, top), egui::vec2(total_w, row_h));
        ui.painter().rect_filled(header, 0, header_bg);
        ui.painter().hline(header.x_range(), header.bottom(), line);
        for (c, name) in names.iter().enumerate() {
            let r =
                egui::Rect::from_x_y_ranges(x_of(c) + PAD..=x_of(c + 1) - PAD, header.y_range());
            let strong = egui::FontId::new(font.size, crate::ui::fonts::semibold());
            if crate::theme::paint_text(ui, r, name, strong, text, false) {
                ui.interact(
                    r,
                    ui.scope_id().with(("table-head", c)),
                    egui::Sense::hover(),
                )
                .on_hover_text(name);
            }
            let edge = egui::Rect::from_center_size(
                egui::pos2(x_of(c + 1), header.center().y),
                egui::vec2(8.0, row_h),
            );
            let handle = ui.interact(
                edge,
                ui.scope_id().with(("table-resize", c)),
                egui::Sense::click_and_drag(),
            );
            crate::accessibility::set_node(
                ui,
                handle.id,
                egui::accesskit::Role::Splitter,
                format!("Resize {name}"),
                None,
                None,
            );
            if handle.hovered() || handle.dragged() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                ui.painter().vline(x_of(c + 1), header.y_range(), line);
            }
            if handle.dragged() {
                resized = Some((c, (widths[c] + handle.drag_delta().x).max(MIN_COL)));
            }
            if handle.double_clicked() {
                fit = Some(c);
            }
        }
    });
    if let Some((c, w)) = resized {
        session.layout.widths[c] = w;
        session.layout_changed = true;
    }
    if let Some(c) = fit {
        session.layout.widths[c] = fit_width(ui, &font, &names[c], rows, c);
        session.layout_changed = true;
    }
    if let Some(text) = copy {
        ui.ctx().copy_text(text);
    }
}

fn footer(ui: &mut egui::Ui, session: &mut Session, wake: &Wake) {
    let index = session.index();
    let pages = session.pages();
    let shown = session.page.rows.len() as u64;
    ui.horizontal(|ui| {
        if crate::theme::icon_button_sized(ui, crate::theme::glyph::PREVIOUS, index > 0, 26.0, 12.0)
            .on_hover_text("First page")
            .clicked()
        {
            session.go(0, wake);
        }
        if crate::theme::icon_button_sized(
            ui,
            crate::theme::glyph::CHEVRON_LEFT,
            index > 0,
            26.0,
            12.0,
        )
        .on_hover_text("Previous page")
        .clicked()
        {
            session.go(index - 1, wake);
        }
        if crate::theme::icon_button_sized(
            ui,
            crate::theme::glyph::CHEVRON_RIGHT,
            session.has_next(),
            26.0,
            12.0,
        )
        .on_hover_text("Next page")
        .clicked()
        {
            session.go(index + 1, wake);
        }
        if crate::theme::icon_button_sized(
            ui,
            crate::theme::glyph::NEXT,
            pages.is_some_and(|p| index + 1 < p),
            26.0,
            12.0,
        )
        .on_hover_text("Last page")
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
