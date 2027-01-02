//! "Search in files": a glass drawer on the right of the window with name, contents, type, date
//! and size filters, and a status line; the results show in the file list.

use std::path::PathBuf;

use eframe::egui::{
    self, Align, FontId, Key, Layout, Pos2, Rect, Response, RichText, Sense, Stroke, Ui, Vec2,
};

use crate::{
    fonts,
    search::FileKind,
    theme::{self, Theme, glyph},
    ui::widgets::{
        chip, date_field, field_error, field_flagged, ghost_button, heading, heading_with_tip,
        primary_button, switch,
    },
};

pub(crate) use super::state::SearchState;
use super::state::*;

pub(crate) const DRAWER_W: f32 = 392.0;

pub(super) enum Action {
    Start,
    Cancel,
    Close,
    Reset,
    Save,
    Load(Form),
    Forget(usize),
}

/// `current` is searched when the folder field is empty; `label` names it ("current folder").
pub(super) fn show(
    ui: &mut Ui,
    search: &mut SearchState,
    current: PathBuf,
    label: &str,
    shown: bool,
) -> Vec<Action> {
    let t = Theme::get(ui.ctx());
    let mut actions = Vec::new();
    let full = ui.max_rect();
    if t.liquid.is_none() {
        ui.painter()
            .vline(full.left() + 0.5, full.y_range(), Stroke::new(1.0, t.line));
    }
    ui.add_space(14.0);
    header(ui, &t, &mut actions);
    ui.add_space(10.0);

    let has_results = search.report.is_some() || search.running();
    let form_h = if has_results {
        (ui.available_height() * 0.62).max(220.0)
    } else {
        ui.available_height() - 64.0
    };
    egui::ScrollArea::vertical()
        .id_salt("search-form")
        .max_height(form_h)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.add_space(2.0);
            form_ui(ui, &t, search, current, label, &mut actions);
            ui.add_space(6.0);
        });
    ui.add_space(8.0);
    footer(ui, &t, search, &mut actions);
    if let Some(error) = &search.error {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(18.0);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - 18.0);
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
            });
        });
    }
    if has_results {
        ui.add_space(10.0);
        results_ui(ui, &t, search, shown);
    }

    actions
}

fn form_ui(
    ui: &mut Ui,
    t: &Theme,
    search: &mut SearchState,
    current: PathBuf,
    label: &str,
    actions: &mut Vec<Action>,
) {
    let error = |field| search.invalid_at(field).map(str::to_owned);
    let (root_error, criteria_error, content_error) = (
        error(Field::Root),
        error(Field::Criteria),
        error(Field::Content),
    );
    let (dates_error, sizes_error) = (error(Field::Dates), error(Field::Sizes));
    let enabled = !search.running();
    let f = &mut search.form;
    let collapsed = &mut search.filters_collapsed;
    let pad = 18.0;
    let mut submit = false;
    let inner = |ui: &mut Ui, add: &mut dyn FnMut(&mut Ui)| {
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.vertical(|ui| {
                ui.set_width(ui.available_width() - pad);
                add(ui);
            });
        });
    };
    ui.add_enabled_ui(enabled, |ui| {
        inner(ui, &mut |ui| {
            heading(ui, t, "Folder path");
            ui.horizontal(|ui| {
                let w = ui.available_width() - 40.0;
                let r = field_flagged(
                    ui,
                    t,
                    "root",
                    f.root.text_mut(),
                    &format!("{}  ({label})", current.display()),
                    Some(glyph::FOLDER),
                    w,
                    root_error.is_some(),
                );
                if r.changed() {
                    f.root.apply_edit();
                }
                submit |= entered(ui, &r);
                // An empty field already means the current folder.
                let changed =
                    !f.root.text().trim().is_empty() && f.root.value() != current.as_path();
                let tip = if changed {
                    format!("Use the {label} ({})", current.display())
                } else {
                    format!("Searching the {label}")
                };
                let here = theme::icon_button_sized(ui, glyph::SYNC, changed, 34.0, 15.0)
                    .on_hover_text(tip);
                if here.clicked() {
                    f.root = current.clone().into();
                }
            });
            if let Some(message) = &root_error {
                field_error(ui, message);
            }

            heading(ui, t, "File name");
            let w = ui.available_width();
            let name = field_flagged(
                ui,
                t,
                "name",
                &mut f.name_pattern,
                "e.g. report or *.pdf",
                Some(glyph::DOCUMENT),
                w,
                criteria_error.is_some(),
            );
            submit |= entered(ui, &name);
            if std::mem::take(&mut search.focus) {
                name.request_focus();
            }

            heading_with_tip(ui, t, "Find text", |ui| text_search_tip(ui, t));
            let r = field_flagged(
                ui,
                t,
                "content",
                &mut f.content_pattern,
                "Words or phrase inside files",
                Some(glyph::SEARCH),
                w,
                criteria_error.is_some() || content_error.is_some(),
            );
            submit |= entered(ui, &r);
            if let Some(message) = criteria_error.as_ref().or(content_error.as_ref()) {
                field_error(ui, message);
            }
            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                toggle_chip(ui, t, "Aa", "Match case", &mut f.match_case);
                toggle_chip(ui, t, "ab", "Whole word", &mut f.whole_word);
                toggle_chip(ui, t, ".*", "Regex", &mut f.regex);
            });

            if filters_header(ui, t, f, *collapsed) {
                *collapsed = !*collapsed;
            }
            if *collapsed {
                return;
            }
            heading(ui, t, "File type");
            chips(ui, |ui| {
                for k in FileKind::ALL {
                    if chip(ui, t, k.label(), f.kind == k).clicked() {
                        f.kind = k;
                    }
                }
            });

            heading(ui, t, "Date modified");
            chips(ui, |ui| {
                for (d, label) in DatePreset::ALL {
                    if chip(ui, t, label, f.date == d).clicked() {
                        f.date = d;
                    }
                }
            });
            if f.date == DatePreset::Custom {
                ui.add_space(6.0);
                let invalid = dates_error.is_some();
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 30.0) / 2.0;
                    date_field(ui, t, "from", &mut f.date_from, "From", w, invalid);
                    range_dash(ui, t);
                    date_field(ui, t, "to", &mut f.date_to, "To", w, invalid);
                });
            }
            if let Some(message) = &dates_error {
                field_error(ui, message);
            }

            heading(ui, t, "Size");
            chips(ui, |ui| {
                for (s, label, tip) in SizePreset::ALL {
                    let r = chip(ui, t, label, f.size == s);
                    let r = if tip.is_empty() {
                        r
                    } else {
                        r.on_hover_text(tip)
                    };
                    if r.clicked() {
                        f.size = s;
                    }
                }
            });
            if f.size == SizePreset::Custom {
                ui.add_space(6.0);
                submit |= range_fields(
                    ui,
                    t,
                    ("min", &mut f.size_min),
                    ("max", &mut f.size_max),
                    "e.g. 10 MB",
                    sizes_error.is_some(),
                );
            }
            if let Some(message) = &sizes_error {
                field_error(ui, message);
            }

            ui.add_space(14.0);
            ui.horizontal(|ui| {
                switch(ui, t, &mut f.include_hidden);
                ui.add_space(6.0);
                ui.label(RichText::new("Include hidden and system files").color(t.text));
            });
        });
    });
    if submit && enabled {
        actions.push(Action::Start);
    }
}

fn footer(ui: &mut Ui, t: &Theme, search: &mut SearchState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_enabled_ui(!search.running(), |ui| {
            let saved = ghost_button(ui, t, Some(glyph::STAR), "Saved", true)
                .on_hover_text("Saved searches");
            egui::Popup::menu(&saved).show(|ui| {
                ui.set_min_width(240.0);
                if ui.button(theme::mi("Save this search")).clicked() {
                    actions.push(Action::Save);
                }
                if !search.saved.is_empty() {
                    ui.separator();
                }
                for (i, s) in search.saved.iter().enumerate().rev() {
                    let r = ui.button(&s.label);
                    if r.clicked() {
                        actions.push(Action::Load(s.form.clone()));
                    }
                    r.context_menu(|ui| {
                        if ui.button(theme::mi("Remove")).clicked() {
                            actions.push(Action::Forget(i));
                        }
                    });
                }
            });
            if ghost_button(ui, t, Some(crate::theme::glyph::UNDO), "Reset", false)
                .on_hover_text("Clear all fields and filters")
                .clicked()
            {
                actions.push(Action::Reset);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(18.0);
            if search.running() {
                if primary_button(ui, t, glyph::CLOSE, "Stop").clicked() {
                    actions.push(Action::Cancel);
                }
            } else if primary_button(ui, t, glyph::SEARCH, "Search")
                .on_hover_text("Enter")
                .clicked()
            {
                actions.push(Action::Start);
            }
        });
    });
}

/// `shown`: a tab still shows the results (Esc or opening a folder leaves them).
fn results_ui(ui: &mut Ui, t: &Theme, search: &SearchState, shown: bool) {
    let r = ui.available_rect_before_wrap();
    ui.painter().hline(
        r.left() + 18.0..=r.right() - 18.0,
        r.top(),
        Stroke::new(1.0, t.line),
    );
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        if search.running() {
            crate::ui::widgets::busy_ring(ui, 14.0);
            ui.label(
                RichText::new(if search.stopping() {
                    "Stopping…"
                } else {
                    "Searching…"
                })
                .color(t.muted),
            );
            return;
        }
        let Some(report) = &search.report else {
            return;
        };
        // The results themselves are in the file list.
        let n = report.results.len();
        let place = if shown { " in the file list" } else { "" };
        ui.label(
            RichText::new(match n {
                0 => "No results".to_owned(),
                1 => format!("1 result{place}"),
                n => format!("{} results{place}", crate::boxsearch::thousands(n)),
            })
            .font(FontId::new(t.font, fonts::semibold()))
            .color(t.text),
        );
        let mut meta = Vec::new();
        if report.indexed && report.note.is_none() {
            meta.push("from Windows Search".to_owned());
        } else if report.indexed {
            meta.push("from the index".to_owned());
        }
        if report.truncated {
            meta.push("limit reached".to_owned());
        }
        if report.cancelled {
            meta.push("stopped".to_owned());
        }
        if !meta.is_empty() {
            ui.label(
                RichText::new(meta.join(" · "))
                    .color(t.muted)
                    .size(t.small()),
            );
        }
        let mut notes = Vec::new();
        if let Some(n) = &report.note {
            notes.push(n.clone());
        }
        if report.truncated {
            notes.push("Stopped at the result limit; change it in Settings › Search.".to_owned());
        }
        if report.skipped_large + report.skipped_binary > 0 {
            notes.push(format!(
                "Skipped {} large and {} binary file(s) when matching text.",
                report.skipped_large, report.skipped_binary
            ));
        }
        if report.error_count > 0 {
            notes.push(format!(
                "{} folder(s) couldn't be read:",
                report.error_count
            ));
            notes.extend(report.errors.iter().cloned());
        }
        if !notes.is_empty() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(18.0);
                let color = if report.error_count > 0 {
                    t.warn
                } else {
                    t.muted
                };
                let g = if report.error_count > 0 {
                    glyph::WARNING
                } else {
                    glyph::INFO
                };
                let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                theme::paint_glyph(ui, rect.center(), g, 13.0, color);
                resp.on_hover_ui(|ui| {
                    ui.set_max_width(360.0);
                    for n in &notes {
                        ui.label(n);
                    }
                });
            });
        }
    });
}

// ---- building blocks ------------------------------------------------------------------

/// Which files "Find text" reads: `documents::read` and the content crate's `kind_of`.
fn text_search_tip(ui: &mut Ui, t: &Theme) {
    ui.label(RichText::new("Finds text inside").strong());
    for line in [
        "Word, Excel and PowerPoint (.docx, .xlsx, .pptx, with their macro and template forms)",
        "OpenDocument (.odt, .ods, .odp)",
        "PDF, RTF and HTML",
        "Any other file that holds plain text, such as .txt, .csv, .json or code",
    ] {
        ui.label(format!("•  {line}"));
    }
    ui.add_space(4.0);
    ui.label(
        "Skipped: older .doc, .xls and .ppt files, images, archives and other binary files, \
         text files over 8 MB, RTF and HTML over 16 MB, and other documents over 64 MB.",
    );
    ui.add_space(4.0);
    ui.label(
        RichText::new(
            "Indexed folders are searched with Windows Search, which reads the types it \
             supports. Match case and Regex always read files directly.",
        )
        .color(t.muted),
    );
}

fn header(ui: &mut Ui, t: &Theme, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.add_space(18.0);
        let (badge, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
        theme::gloss_fill(ui.painter(), badge, 10.0, t.accent_soft, t);
        theme::paint_glyph(ui, badge.center(), glyph::SEARCH, 17.0, t.accent);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(
                RichText::new("Search in files")
                    .font(FontId::new(t.font + 3.0, fonts::semibold()))
                    .color(t.text),
            );
            ui.label(
                RichText::new("Name, text, type, date and size")
                    .size(t.small() + 0.5)
                    .color(t.muted),
            );
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add_space(12.0);
            if theme::icon_button_sized(ui, glyph::CLOSE, true, 32.0, 11.0)
                .on_hover_text("Close (Ctrl+Shift+F)")
                .clicked()
            {
                actions.push(Action::Close);
            }
        });
    });
}

/// The "Filters" row: a heading, a summary of active filters and a chevron. Returns true when clicked.
fn filters_header(ui: &mut Ui, t: &Theme, f: &Form, collapsed: bool) -> bool {
    ui.add_space(12.0);
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect.expand2(Vec2::new(6.0, 0.0)), 6, t.hover);
    }
    let p = ui.painter();
    p.text(
        Pos2::new(rect.left(), rect.center().y),
        egui::Align2::LEFT_CENTER,
        "FILTERS",
        FontId::new(t.small() - 0.5, fonts::semibold()),
        t.muted,
    );
    let active = active_filters(f);
    let summary = if active.is_empty() {
        "None".to_owned()
    } else {
        active.join(" · ")
    };
    let right = rect.right() - 22.0;
    let galley = p.layout_no_wrap(
        summary,
        FontId::proportional(t.small()),
        if active.is_empty() { t.faint } else { t.accent },
    );
    let w = galley.size().x.min(right - rect.left() - 80.0);
    let pos = Pos2::new(right - w, rect.center().y - galley.size().y / 2.0);
    p.with_clip_rect(Rect::from_min_max(pos, Pos2::new(right, rect.bottom())))
        .galley(pos, galley, t.text);
    let chevron = if collapsed {
        glyph::CHEVRON_DOWN
    } else {
        glyph::CHEVRON_UP
    };
    theme::paint_glyph(
        ui,
        Pos2::new(rect.right() - 7.0, rect.center().y),
        chevron,
        11.0,
        t.muted,
    );
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn range_fields(
    ui: &mut Ui,
    t: &Theme,
    from: (&str, &mut String),
    to: (&str, &mut String),
    hint: &str,
    invalid: bool,
) -> bool {
    ui.horizontal(|ui| {
        let w = (ui.available_width() - 30.0) / 2.0;
        let a = field_flagged(
            ui,
            t,
            from.0,
            from.1,
            &format!("From  {hint}"),
            None,
            w,
            invalid,
        );
        range_dash(ui, t);
        let b = field_flagged(ui, t, to.0, to.1, &format!("To  {hint}"), None, w, invalid);
        entered(ui, &a) || entered(ui, &b)
    })
    .inner
}

/// The dash between a range's two fields.
fn range_dash(ui: &mut Ui, t: &Theme) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 34.0), Sense::hover());
    ui.painter().text(
        r.center(),
        egui::Align2::CENTER_CENTER,
        "–",
        FontId::proportional(t.font),
        t.muted,
    );
}

/// Enter pressed in a single-line field (which drops focus on Enter).
fn entered(ui: &Ui, r: &Response) -> bool {
    r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}

fn chips(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
        add(ui);
    });
}

/// An on/off chip with a short monospace symbol, like the find bars in code editors.
fn toggle_chip(ui: &mut Ui, t: &Theme, symbol: &str, label: &str, on: &mut bool) {
    let text = format!("{symbol}  {label}");
    if chip(ui, t, &text, *on).clicked() {
        *on = !*on;
    }
}
