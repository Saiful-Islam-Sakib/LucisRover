//! Settings pages/components.

use super::super::widgets::{row, section, shown};
use crate::theme::{self, Theme, glyph};
use eframe::egui::{RichText, Ui, Vec2};

pub(in crate::features::settings) fn components_page(
    ui: &mut Ui,
    t: &Theme,
    state: &crate::tools::State,
    wsl_status: &str,
) -> Option<crate::tools::Action> {
    use crate::tools::{Action, Comp};
    let crate::tools::State {
        info,
        available,
        busy,
        message,
        detected,
        checked,
        check_output,
        ..
    } = state;
    let idle = busy.is_none() && !state.requests_blocked;
    let mut action = (!state.detection_requested && idle).then_some(Action::Detect);
    if shown(
        ui,
        t,
        "components programs tools install update check for updates winget",
    ) {
        ui.label(
            RichText::new(
                "Optional programs used by some features. Rclone is downloaded on demand after \
                 its signed release is verified; other packages use their listed installer. \
                 Items marked with a shield ask for administrator rights.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_enabled_ui(idle, |ui| {
                if crate::ui::widgets::ghost_button(
                    ui,
                    t,
                    Some(glyph::REFRESH),
                    "Recheck components",
                    false,
                )
                .clicked()
                {
                    action = Some(Action::Detect);
                }
                if crate::ui::widgets::ghost_button(
                    ui,
                    t,
                    Some(glyph::REFRESH),
                    "Check for updates",
                    false,
                )
                .clicked()
                {
                    action = Some(Action::CheckUpdates);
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
                    action = Some(Action::UpdateAll);
                }
            });
        });
        if let Some(b) = &busy {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(RichText::new(b).size(t.small()).color(t.text));
            });
        } else {
            let installation = state.installation_result.as_ref();
            let message = message
                .as_ref()
                .filter(|message| Some(*message) != installation);
            for result in installation.into_iter().chain(message) {
                let (text, color) = match result {
                    Ok(text) => (text.as_str(), t.muted),
                    Err(error) => (error.as_str(), t.danger),
                };
                if !text.is_empty() {
                    ui.label(RichText::new(text).size(t.small()).color(color));
                }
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
                        for output in check_output {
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
        let presence = crate::tools::presence(info.get(&c), *detected);
        let status = match &presence {
            crate::tools::Presence::Unknown => {
                if busy.is_some() {
                    "Checking…".to_owned()
                } else {
                    "Not checked yet. Press Recheck components.".to_owned()
                }
            }
            crate::tools::Presence::Failed(error) => format!("Could not verify: {error}"),
            crate::tools::Presence::Missing => "Not installed".to_owned(),
            crate::tools::Presence::Installed if let Some(error) = &i.error => {
                format!("Installed; version could not be verified: {error}")
            }
            crate::tools::Presence::Installed => {
                if let Some(v) = available.get(&c) {
                    let label = if checked.contains(&c) {
                        "Update reported"
                    } else {
                        "Previously reported update (recheck needed)"
                    };
                    format!(
                        "{label}: {} → {v}",
                        i.version.as_deref().unwrap_or("installed")
                    )
                } else {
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
                        " · managed by Lucis Rover"
                    } else {
                        ""
                    };
                    format!("{v}{b}{up}")
                }
            }
        };
        let desc = if c == Comp::Wsl {
            format!("{}\n{status}\n{wsl_status}", c.purpose())
        } else {
            format!("{}\n{status}", c.purpose())
        };
        row(ui, t, c.label(), &desc, |ui| {
            let label = match &presence {
                crate::tools::Presence::Missing => Some("Install"),
                crate::tools::Presence::Installed
                    if i.error.is_none() && available.contains_key(&c) =>
                {
                    Some("Update")
                }
                crate::tools::Presence::Unknown | crate::tools::Presence::Failed(_) => None,
                crate::tools::Presence::Installed => None,
            };
            if let Some(a) = label {
                let (b, install_action) = install_button(ui, c, a, idle && *detected);
                if c.needs_admin() {
                    let _ = b.on_hover_text("Windows will ask for administrator permission");
                }
                if install_action.is_some() {
                    action = install_action;
                }
            }
            if label.is_some() && c.needs_admin() {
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
    if shown(ui, t, "Windows Search service indexed search feature") {
        let desc = match &state.windows_search {
            Some(Ok(true)) => "Available and running; indexed searches are available.".to_owned(),
            Some(Ok(false)) => {
                "Available but stopped; indexed searches fall back to local scanning.".to_owned()
            }
            Some(Err(error)) => format!(
                "Unavailable or couldn't be verified: {error}\nCheck Windows Optional Features, then recheck components."
            ),
            None if busy.is_some() => "Checking the Windows Search service…".to_owned(),
            None => {
                "Not checked yet. Press Recheck components to inspect the Windows Search service."
                    .to_owned()
            }
        };
        row(ui, t, "Windows Search", &desc, |_| {});
    }
    if shown(ui, t, "long paths 260 characters MAX_PATH LongPathsEnabled") {
        let can_enable = matches!(&state.long_paths, Some(Ok(false)));
        let desc = match &state.long_paths {
            Some(Ok(true)) => {
                "On in Windows: opted-in programs can use paths longer than 260 characters. Filesystem limits still apply."
            }
            Some(Ok(false)) => {
                "Off in Windows: Lucis Rover still handles long paths itself, but external programs may fail."
            }
            Some(Err(error)) => error,
            None if busy.is_some() => "Checking Windows settings…",
            None => "Not verified. Check for updates to retry reading Windows settings.",
        };
        row(ui, t, "Long paths", desc, |ui| {
            if can_enable {
                if ui
                    .add_enabled(idle, crate::ui::widgets::icon_text(crate::theme::glyph::POWER, "Turn on"))
                    .on_hover_text("Changes a Windows system-wide setting; Windows will ask for administrator permission")
                    .clicked()
                {
                    action = Some(Action::EnableLongPaths);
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
    action
}

fn install_button(
    ui: &mut Ui,
    component: crate::tools::Comp,
    label: &str,
    enabled: bool,
) -> (eframe::egui::Response, Option<crate::tools::Action>) {
    let response = ui.add_enabled(
        enabled,
        crate::ui::widgets::icon_text(crate::theme::glyph::DOWNLOAD, label),
    );
    let action = response
        .clicked()
        .then_some(crate::tools::Action::Install(component));
    (response, action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};

    fn render_install_button(
        context: &egui::Context,
        enabled: bool,
        events: Vec<Event>,
    ) -> (Rect, Option<crate::tools::Action>) {
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(700.0, 300.0))),
            events,
            ..Default::default()
        };
        let mut rect = Rect::NOTHING;
        let mut action = None;
        let mut output = context.run_ui(input, |ui| {
            let (response, clicked) =
                install_button(ui, crate::tools::Comp::Git, "Install", enabled);
            rect = response.rect;
            action = clicked;
        });
        output.textures_delta.clear();
        (rect, action)
    }

    fn click_install(
        context: &egui::Context,
        enabled: bool,
        pos: Pos2,
    ) -> Option<crate::tools::Action> {
        let mut action = None;
        for pressed in [true, false] {
            let events = vec![
                Event::PointerMoved(pos),
                Event::PointerButton {
                    pos,
                    button: PointerButton::Primary,
                    pressed,
                    modifiers: Modifiers::default(),
                },
            ];
            action = render_install_button(context, enabled, events).1;
        }
        action
    }

    #[test]
    fn install_control_emits_only_an_explicit_enabled_click() {
        let context = egui::Context::default();
        let (rect, action) = render_install_button(&context, false, Vec::new());
        assert!(rect.width() > 0.0 && action.is_none());
        assert!(click_install(&context, false, rect.center()).is_none());
        let context = egui::Context::default();
        let (rect, action) = render_install_button(&context, true, Vec::new());
        assert!(action.is_none());
        assert!(matches!(
            click_install(&context, true, rect.center()),
            Some(crate::tools::Action::Install(crate::tools::Comp::Git))
        ));
    }

    #[test]
    fn opening_components_page_requests_detection_but_never_installation() {
        let context = egui::Context::default();
        let state = crate::tools::State {
            detected: true,
            detection_requested: true,
            ..Default::default()
        };
        let mut action = None;
        let mut output = context.run_ui(RawInput::default(), |ui| {
            let theme = Theme::get(ui.ctx());
            action = components_page(ui, &theme, &state, "WSL status");
        });
        output.textures_delta.clear();
        assert!(action.is_none());
    }
}
