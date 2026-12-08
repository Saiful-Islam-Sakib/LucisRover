//! Settings pages/components.

use super::super::widgets::{row, section, shown};
use crate::theme::{self, Theme, glyph};
use eframe::egui::{Button, RichText, Ui, Vec2};

pub(in crate::features::settings) fn components_page(
    ui: &mut Ui,
    t: &Theme,
    comps: &crate::tools::Components,
) {
    use crate::tools::Comp;
    comps.detect(false);
    let (info, available, busy, message, detected, checked, check_output) = {
        let s = comps.state.lock().unwrap();
        (
            s.info.clone(),
            s.available.clone(),
            s.busy.clone(),
            s.message.clone(),
            s.detected,
            s.checked.clone(),
            s.check_output.clone(),
        )
    };
    if shown(
        ui,
        t,
        "components programs tools install update check for updates winget",
    ) {
        ui.label(
            RichText::new(
                "Optional programs that some features use. They're installed and updated with \
                 winget, Windows' package manager; items marked with a shield ask for \
                 administrator rights.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(busy.is_none(), |ui| {
                if crate::ui::widgets::ghost_button(
                    ui,
                    t,
                    Some(glyph::REFRESH),
                    "Check for updates",
                    false,
                )
                .clicked()
                {
                    comps.check_updates();
                }
                let n = available
                    .keys()
                    .filter(|c| info.get(c).is_some_and(|i| i.installed()))
                    .count();
                if n > 0
                    && crate::ui::widgets::ghost_button(
                        ui,
                        t,
                        Some(glyph::DOWNLOAD),
                        &format!("Update all ({n})"),
                        false,
                    )
                    .clicked()
                {
                    comps.update_all();
                }
            });
        });
        if let Some(b) = &busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(b).size(t.small()).color(t.text));
            });
        } else if let Some(m) = &message {
            let (text, color) = match m {
                Ok(m) => (m.as_str(), t.muted),
                Err(e) => (e.as_str(), t.danger),
            };
            if !text.is_empty() {
                ui.label(RichText::new(text).size(t.small()).color(color));
            }
        }
        if !check_output.is_empty() {
            ui.collapsing("Update-check output (including source warnings)", |ui| {
                ui.label(
                    RichText::new("These sources report available updates; an empty list is not proof every installed version is current.")
                        .size(t.small())
                        .color(t.muted),
                );
                eframe::egui::ScrollArea::vertical()
                    .id_salt("component-update-output")
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for output in &check_output {
                            ui.label(RichText::new(output.source).strong());
                            ui.label(RichText::new(&output.text).monospace().size(t.small()));
                        }
                    });
            });
        }
    }
    section(ui, "COMPONENTS", t);
    for c in Comp::ALL {
        let i = info.get(&c).cloned().unwrap_or_default();
        let status = if !detected {
            "Checking…".to_owned()
        } else if let Some(error) = &i.error {
            format!("Could not verify: {error}")
        } else if let Some(v) = available.get(&c).filter(|_| i.installed()) {
            let label = if checked.contains(&c) {
                "Update reported"
            } else {
                "Previously reported update (recheck needed)"
            };
            format!(
                "{label}: {} → {v}",
                i.version.as_deref().unwrap_or("installed")
            )
        } else if i.installed() {
            let v = i
                .version
                .as_deref()
                .map(|v| format!("Version {v}"))
                .unwrap_or_else(|| "Installed".to_owned());
            let up = if checked.contains(&c) {
                " · no update reported"
            } else {
                ""
            };
            let b = if i.bundled {
                " · included with the app"
            } else {
                ""
            };
            format!("{v}{b}{up}")
        } else {
            "Not installed".to_owned()
        };
        let desc = format!("{}\n{status}", c.purpose());
        row(ui, t, c.label(), &desc, |ui| {
            let action = if !i.installed() {
                Some("Install")
            } else if available.contains_key(&c) {
                Some("Update")
            } else {
                None
            };
            if let Some(a) = action {
                let b = ui.add_enabled(busy.is_none() && detected, Button::new(a));
                let b = if c.needs_admin() {
                    b.on_hover_text("Windows will ask for administrator permission")
                } else {
                    b
                };
                if b.clicked() {
                    comps.install(c);
                }
            }
            if action.is_some() && c.needs_admin() {
                theme::paint_glyph(
                    ui,
                    ui.cursor().right_center() - Vec2::new(10.0, 0.0),
                    glyph::SHIELD,
                    12.0,
                    t.faint,
                );
                ui.add_space(20.0);
            }
        });
    }
    section(ui, "WINDOWS SETTINGS", t);
    if shown(ui, t, "long paths 260 characters MAX_PATH LongPathsEnabled") {
        let setting = crate::tools::long_paths_enabled();
        let can_enable = matches!(&setting, Ok(false));
        let desc = match setting {
            Ok(true) => "On: opted-in Windows programs can use paths longer than 260 characters. Filesystem limits still apply.".to_owned(),
            Ok(false) => "Off: Lucis Rover still handles long paths itself, but programs it opens them in may fail.".to_owned(),
            Err(error) => error,
        };
        row(ui, t, "Long paths", &desc, |ui| {
            if can_enable {
                if ui
                    .add_enabled(busy.is_none(), Button::new("Turn on"))
                    .on_hover_text("Windows will ask for administrator permission")
                    .clicked()
                {
                    comps.enable_long_paths();
                }
                theme::paint_glyph(
                    ui,
                    ui.cursor().right_center() - Vec2::new(10.0, 0.0),
                    glyph::SHIELD,
                    12.0,
                    t.faint,
                );
                ui.add_space(20.0);
            }
        });
    }
}
