//! The batch rename dialog: rules on top, a live old → new preview below. Opens from F2 with
//! several items selected, the context menu or the command palette.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use egui::{Button, Id, Key, Modal, RichText, TextEdit, Ui};
use lucis_rover_ops::batch::{self, Case, Item, Preview, Rules, Scope};
use lucis_rover_ops::exec::Policy;

use crate::app::App;
use crate::jobs::What;
use crate::theme::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExtMode {
    Keep,
    Lower,
    Change,
}

pub(crate) struct BatchRename {
    side: usize,
    items: Vec<Item>,
    rules: Rules,
    ext_mode: ExtMode,
    ext_text: String,
    /// Lower-case paths of everything in the items' folders, to flag clashes without disk reads
    /// every frame.
    taken: HashSet<String>,
    cache: Option<(Rules, Result<Vec<Preview>, String>)>,
    focus: u8,
}

impl BatchRename {
    fn effective_rules(&self) -> Rules {
        let mut r = self.rules.clone();
        r.ext_lower = self.ext_mode == ExtMode::Lower;
        r.new_ext = (self.ext_mode == ExtMode::Change).then(|| self.ext_text.trim().to_owned());
        r
    }

    fn preview(&mut self) -> &Result<Vec<Preview>, String> {
        let rules = self.effective_rules();
        if self.cache.as_ref().is_none_or(|(r, _)| *r != rules) {
            let taken = &self.taken;
            let exists = |p: &Path| taken.contains(&p.to_string_lossy().to_lowercase());
            let result = batch::preview(&self.items, &rules, &exists);
            self.cache = Some((rules, result));
        }
        &self.cache.as_ref().expect("just filled").1
    }
}

fn listing(dirs: &HashSet<PathBuf>) -> HashSet<String> {
    dirs.iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .map(|e| e.path().to_string_lossy().to_lowercase())
        .collect()
}

impl App {
    /// Opens the dialog for the selection on side `s` (in the order shown).
    pub(crate) fn open_batch_rename(&mut self, s: usize) {
        let items: Vec<Item> = self
            .pane(s)
            .selected_entries()
            .map(|e| Item {
                path: e.path.clone(),
                is_dir: e.is_dir,
                date: e
                    .modified
                    .map(|m| {
                        chrono::DateTime::<chrono::Local>::from(m)
                            .format("%Y-%m-%d")
                            .to_string()
                    })
                    .unwrap_or_default(),
            })
            .collect();
        if items.is_empty() {
            self.notify("Select the files or folders to rename first.");
            return;
        }
        let dirs: HashSet<PathBuf> = items
            .iter()
            .filter_map(|i| i.path.parent().map(Path::to_path_buf))
            .collect();
        self.batch = Some(BatchRename {
            side: s,
            items,
            rules: Rules::default(),
            ext_mode: ExtMode::Keep,
            ext_text: String::new(),
            taken: listing(&dirs),
            cache: None,
            focus: 3,
        });
    }

    pub(crate) fn batch_rename_window(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(b) = &mut self.batch else {
            return;
        };
        // Before the text fields see it: Enter in a single-line field would just unfocus it.
        let mut apply = ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::Enter));
        let mut close = false;
        let count = b.items.len();
        let r = Modal::new(Id::unique("batch-rename")).show(ctx, |ui| {
            ui.set_width(720.0);
            ui.heading(format!(
                "Rename {count} item{}",
                if count == 1 { "" } else { "s" }
            ));
            ui.label(
                RichText::new("Changes show in the preview below. Ctrl+Z undoes the whole batch.")
                    .color(t.muted),
            );
            ui.add_space(10.0);
            rules_grid(ui, b, &t);
            ui.add_space(10.0);
            let (ok, problems, error) = match b.preview() {
                Ok(p) => (
                    p.iter().filter(|p| p.status == batch::Status::Ok).count(),
                    p.iter().filter(|p| p.status.is_problem()).count(),
                    None,
                ),
                Err(e) => (0, 0, Some(e.clone())),
            };
            preview_table(ui, b, &t);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if let Some(e) = &error {
                    ui.label(RichText::new(format!("Invalid pattern: {e}")).color(t.danger));
                } else {
                    let mut s = format!("{ok} will be renamed");
                    if problems > 0 {
                        s.push_str(&format!(" · {problems} skipped"));
                    }
                    ui.label(RichText::new(s).color(if problems > 0 { t.warn } else { t.muted }));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Cancel").clicked() {
                        close = true;
                    }
                    let label = format!("Rename {ok}");
                    if ui
                        .add_enabled(ok > 0, Button::new(label).fill(t.accent_soft))
                        .clicked()
                    {
                        apply = true;
                    }
                });
            });
        });
        if close || r.should_close() {
            self.batch = None;
            return;
        }
        if apply {
            self.apply_batch_rename();
        }
    }

    fn apply_batch_rename(&mut self) {
        let Some(mut b) = self.batch.take() else {
            return;
        };
        let Ok(previews) = b.preview().clone() else {
            self.batch = Some(b);
            return;
        };
        let salt = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let steps = batch::steps(&previews, salt);
        if steps.is_empty() {
            self.batch = Some(b);
            return;
        }
        let count = previews
            .iter()
            .filter(|p| p.status == batch::Status::Ok)
            .count();
        let folder = b.items[0]
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        self.start_steps(
            What::BatchRename {
                count,
                folder,
                side: b.side,
            },
            steps,
            Policy::Skip,
        );
    }
}

fn rules_grid(ui: &mut Ui, b: &mut BatchRename, t: &Theme) {
    egui::Grid::new("batch-rules")
        .num_columns(2)
        .spacing([14.0, 10.0])
        .show(ui, |ui| {
            ui.label("Find");
            ui.horizontal(|ui| {
                let find = ui.add(
                    TextEdit::singleline(&mut b.rules.find)
                        .hint_text("Text to replace (empty: keep the name)")
                        .desired_width(250.0),
                );
                // The modal's first frames are a hidden sizing pass, so ask a few times.
                if b.focus > 0 {
                    find.request_focus();
                    b.focus -= 1;
                }
                ui.label("with");
                ui.add(
                    TextEdit::singleline(&mut b.rules.replace)
                        .hint_text(if b.rules.regex {
                            "Replacement ($1 = group 1)"
                        } else {
                            "Replacement"
                        })
                        .desired_width(250.0),
                );
            });
            ui.end_row();

            ui.label("");
            ui.horizontal(|ui| {
                ui.checkbox(&mut b.rules.match_case, "Match case");
                ui.checkbox(&mut b.rules.regex, "Regular expression");
                ui.add_space(8.0);
                egui::ComboBox::from_id_salt("batch-scope")
                    .selected_text(b.rules.scope.label())
                    .width(170.0)
                    .show_ui(ui, |ui| {
                        for s in Scope::ALL {
                            ui.selectable_value(&mut b.rules.scope, s, s.label());
                        }
                    });
            });
            ui.end_row();

            ui.label("New name");
            ui.vertical(|ui| {
                ui.add(
                    TextEdit::singleline(&mut b.rules.template)
                        .hint_text("{name}")
                        .desired_width(540.0),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    ui.label(RichText::new("Insert").color(t.muted).small());
                    for (token, tip) in [
                        ("{name}", "The name after Find/Replace"),
                        ("{n}", "Counter: 1, 2, 3"),
                        ("{n:3}", "Counter with leading zeros: 001, 002"),
                        ("{date}", "Date modified, 2024-05-31"),
                        ("{parent}", "Name of the containing folder"),
                    ] {
                        if ui
                            .add(Button::new(RichText::new(token).small()).small())
                            .on_hover_text(tip)
                            .clicked()
                        {
                            b.rules.template.push_str(token);
                        }
                    }
                });
            });
            ui.end_row();

            ui.label("Counter");
            ui.horizontal(|ui| {
                ui.label(RichText::new("Start at").color(t.muted));
                ui.add(egui::DragValue::new(&mut b.rules.start).range(-99_999..=999_999));
                ui.add_space(8.0);
                ui.label(RichText::new("Step").color(t.muted));
                ui.add(egui::DragValue::new(&mut b.rules.step).range(-1000..=1000));
                ui.add_space(16.0);
                ui.label(RichText::new("Case").color(t.muted));
                egui::ComboBox::from_id_salt("batch-case")
                    .selected_text(b.rules.case.label())
                    .width(130.0)
                    .show_ui(ui, |ui| {
                        for c in Case::ALL {
                            ui.selectable_value(&mut b.rules.case, c, c.label());
                        }
                    });
            });
            ui.end_row();

            ui.label("Extension");
            ui.horizontal(|ui| {
                ui.radio_value(&mut b.ext_mode, ExtMode::Keep, "Keep");
                ui.radio_value(&mut b.ext_mode, ExtMode::Lower, "lowercase");
                ui.radio_value(&mut b.ext_mode, ExtMode::Change, "Change to");
                ui.add_enabled(
                    b.ext_mode == ExtMode::Change,
                    TextEdit::singleline(&mut b.ext_text)
                        .hint_text("jpg (empty removes it)")
                        .desired_width(150.0),
                );
            });
            ui.end_row();
        });
}

fn preview_table(ui: &mut Ui, b: &mut BatchRename, t: &Theme) {
    let rows: Vec<Preview> = match b.preview() {
        Ok(p) => p.clone(),
        Err(_) => Vec::new(),
    };
    const ROW: f32 = 24.0;
    const ARROW: f32 = 32.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let small = egui::TextStyle::Small.resolve(ui.style());
    // Paints `text` left-aligned in `rect`, clipped so long names never overlap the next column.
    let cell = |ui: &Ui, rect: egui::Rect, text: &str, font: egui::FontId, color: egui::Color32| {
        ui.painter()
            .with_clip_rect(rect.intersect(ui.clip_rect()))
            .text(
                rect.left_center(),
                egui::Align2::LEFT_CENTER,
                text,
                font,
                color,
            );
    };
    egui::Frame::new()
        .fill(t.card_fill())
        .corner_radius(t.card_radius())
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let w = (ui.available_width() - ARROW) / 2.0;
            let (head, _) =
                ui.allocate_exact_size(egui::vec2(w * 2.0 + ARROW, 20.0), egui::Sense::hover());
            let left = egui::Rect::from_min_size(head.min, egui::vec2(w, head.height()));
            cell(ui, left, "Current name", small.clone(), t.muted);
            cell(
                ui,
                left.translate(egui::vec2(w + ARROW, 0.0)),
                "New name",
                small.clone(),
                t.muted,
            );
            ui.separator();
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .auto_shrink([false, true])
                .show_rows(ui, ROW, rows.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for p in &rows[range] {
                        let (row, resp) = ui.allocate_exact_size(
                            egui::vec2(w * 2.0 + ARROW, ROW),
                            egui::Sense::hover(),
                        );
                        let old = egui::Rect::from_min_size(row.min, egui::vec2(w - 8.0, ROW));
                        cell(ui, old, &p.old, font.clone(), t.text);
                        let arrow = egui::Rect::from_min_size(
                            row.min + egui::vec2(w, 0.0),
                            egui::vec2(ARROW, ROW),
                        );
                        ui.painter().text(
                            arrow.center(),
                            egui::Align2::CENTER_CENTER,
                            "→",
                            font.clone(),
                            t.faint,
                        );
                        let (text, color) = match &p.status {
                            batch::Status::Unchanged => (p.new.as_str(), t.faint),
                            batch::Status::Ok => (p.new.as_str(), t.accent),
                            _ => (p.new.as_str(), t.danger),
                        };
                        let new = egui::Rect::from_min_size(
                            row.min + egui::vec2(w + ARROW, 0.0),
                            egui::vec2(w, ROW),
                        );
                        cell(ui, new, text, font.clone(), color);
                        if p.status.is_problem() {
                            resp.on_hover_text(p.status.message());
                        }
                    }
                });
        });
}
