//! Settings pages/updates.

use super::super::state::UpdateAction;
use super::super::widgets::{cards, choice, row, section, shown, toggle};
use crate::fonts;
use crate::settings::Settings;
use crate::theme::{Theme, glyph};
use eframe::egui::{self, Button, FontId, RichText, Ui};

pub(in crate::features::settings) fn updates_page(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    up: &crate::update::Updater,
) -> Option<UpdateAction> {
    use crate::{
        settings::{UpdateCheck, UpdateSource},
        update,
    };
    let mut action = None;
    let installed = update::layout().is_some();
    if let Some(issue) = &up.state.restore_issue
        && shown(
            ui,
            t,
            "updates restore configuration settings recovery retry paused",
        )
    {
        ui.label(RichText::new(issue).size(t.small()).color(t.danger));
        ui.label(
            RichText::new(
                "Retry restores the originally selected snapshot after restart and archives current inputs first. Keep current settings cancels only the request; it does not undo a completed restore prefix.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add_enabled_ui(
            up.state.busy.is_none() && !up.state.requests_blocked,
            |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::REFRESH,
                            "Retry restore and restart",
                        ))
                        .clicked()
                    {
                        action = Some(UpdateAction::ResolveRestore(true));
                    }
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::CHECK,
                            "Keep current settings",
                        ))
                        .clicked()
                    {
                        action = Some(UpdateAction::ResolveRestore(false));
                    }
                });
            },
        );
        ui.add_space(12.0);
    }
    let (busy, message, available, ready, checked) = {
        let st = &up.state;
        (
            st.busy.clone(),
            st.message.clone(),
            st.available.clone(),
            st.ready.clone(),
            st.checked,
        )
    };
    if shown(
        ui,
        t,
        "updates version check for updates install restart update everything latest new",
    ) {
        egui::Frame::new()
            .fill(t.card_fill())
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    RichText::new(format!("Lucis Rover {}", update::VERSION))
                        .font(FontId::new(16.0, fonts::semibold()))
                        .color(t.text),
                );
                let status = if let Some(v) = &ready {
                    format!("Version {v} is installed. Restart to start using it.")
                } else if let Some(m) = &available {
                    format!("Version {} is available.", m.version)
                } else if checked && matches!(message, Some(Ok(_))) {
                    "You have the latest version.".to_owned()
                } else if installed {
                    "Updates are verified against the publisher's signature before they're \
                     installed."
                        .to_owned()
                } else {
                    "This is a development or portable copy: it can check for updates, but \
                     installing them and rolling back need the installed app."
                        .to_owned()
                };
                ui.label(RichText::new(status).size(t.small()).color(t.muted));
                if let Some(m) = available.as_ref().filter(|_| ready.is_none())
                    && !m.notes.trim().is_empty()
                {
                    let notes: String = m.notes.trim().chars().take(700).collect();
                    ui.add_space(4.0);
                    ui.label(RichText::new(notes).size(t.small()).color(t.text));
                }
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.add_enabled_ui(
                        busy.is_none()
                            && !up.state.requests_blocked
                            && up.state.restore_issue.is_none(),
                        |ui| {
                            use crate::ui::widgets::ghost_button;
                            if ready.is_some() {
                                if ghost_button(ui, t, Some(glyph::REFRESH), "Restart now", false)
                                    .clicked()
                                {
                                    action = Some(UpdateAction::Restart);
                                }
                            } else if let Some(m) = available.as_ref().filter(|_| installed)
                                && ghost_button(
                                    ui,
                                    t,
                                    Some(glyph::DOWNLOAD),
                                    &format!("Install {}", m.version),
                                    false,
                                )
                                .clicked()
                            {
                                action = Some(UpdateAction::Install);
                            }
                            if ghost_button(ui, t, Some(glyph::SYNC), "Check for updates", false)
                                .clicked()
                            {
                                action = Some(UpdateAction::Check);
                            }
                            if ghost_button(
                                ui,
                                t,
                                Some(glyph::DOWNLOAD),
                                "Update everything",
                                false,
                            )
                            .on_hover_text(
                                "Install the newest Lucis Rover and update every component \
                                 listed in Settings › Components",
                            )
                            .clicked()
                            {
                                action = Some(UpdateAction::Everything);
                            }
                        },
                    );
                });
                if let Some(issue) = &up.state.health_issue {
                    ui.label(RichText::new(issue).size(t.small()).color(t.danger));
                }
                if let Some(b) = &busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(b).size(t.small()).color(t.text));
                    });
                } else if let Some(Err(e)) = &message {
                    crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
                }
                if !up.state.cleanup_notes.is_empty() {
                    ui.collapsing("Version cleanup details", |ui| {
                        for note in &up.state.cleanup_notes {
                            ui.label(RichText::new(note).size(t.small()).color(t.muted));
                        }
                    });
                }
            });
    }

    section(ui, "UPDATE SOURCE", t);
    choice(
        ui,
        t,
        "Get updates from",
        "Where new versions are published",
        &mut s.update_source,
        &[
            (UpdateSource::GitHub, "GitHub Releases"),
            (UpdateSource::Custom, "Web address or folder"),
        ],
    );
    let (title, desc, hint, value) = match s.update_source {
        UpdateSource::GitHub => (
            "GitHub repository",
            "owner/name of the repository whose latest release is used",
            if update::DEFAULT_REPO.is_empty() {
                "owner/name"
            } else {
                update::DEFAULT_REPO
            },
            &mut s.update_repo,
        ),
        UpdateSource::Custom => (
            "Address or folder",
            "A web address or folder (a network share works too) that holds update.json and \
             the package",
            r"https://… or \\server\share\LucisRover",
            &mut s.update_custom,
        ),
    };
    row(ui, t, title, desc, |ui| {
        ui.add(
            egui::TextEdit::singleline(value)
                .hint_text(hint)
                .desired_width(220.0),
        );
    });

    section(ui, "WHEN TO UPDATE", t);
    cards(
        ui,
        t,
        &mut s.update_check,
        &[
            (UpdateCheck::Notify, "Tell me", "Check at startup, then ask"),
            (
                UpdateCheck::Auto,
                "Automatically",
                "Install quietly; opens on next start",
            ),
            (
                UpdateCheck::Manual,
                "Only when I ask",
                "Never check by itself",
            ),
        ],
    );
    row(
        ui,
        t,
        "Previous versions to keep",
        "Extra receipted versions are retired at the next start. Running, selected, legacy \
         and modified versions or files are kept.",
        |ui| {
            crate::ui::widgets::slider(ui, t, &mut s.keep_versions, 1..=10, |n| n.to_string());
        },
    );

    section(ui, "ROLL BACK", t);
    if !installed {
        if shown(ui, t, "roll back rollback previous version") {
            ui.label(
                RichText::new("Rolling back is available in the installed app.")
                    .size(t.small())
                    .color(t.muted),
            );
        }
        return action;
    }
    let restore_id = egui::Id::unique("rollback-restore");
    let pending_id = egui::Id::unique("rollback-pending");
    let mut restore: bool = ui.data(|d| d.get_temp(restore_id)).unwrap_or(true);
    let mut pending: Option<String> = ui.data(|d| d.get_temp(pending_id)).flatten();
    toggle(
        ui,
        t,
        "Restore settings too",
        "Bring back the settings that were in use with that version. Your current settings are \
         saved first, so switching forward again can restore them.",
        &mut restore,
    );
    for v in &up.state.installed {
        let mut parts = Vec::new();
        if v.running {
            parts.push("Running now");
        } else if v.selected {
            parts.push("Opens next time");
        }
        parts.push(if v.failed {
            "Failed to start"
        } else if v.started_ok {
            "Started fine before"
        } else {
            "Not started yet"
        });
        if v.has_backup {
            parts.push("Settings saved");
        }
        let older = lucis_rover_launcher::cmp_versions(&v.version, update::VERSION)
            == std::cmp::Ordering::Less;
        row(
            ui,
            t,
            &format!("Lucis Rover {}", v.version),
            &parts.join(" · "),
            |ui| {
                if v.running && v.selected {
                    return;
                }
                if pending.as_deref() == Some(v.version.as_str()) {
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::CLOSE,
                            "Cancel",
                        ))
                        .clicked()
                    {
                        pending = None;
                    }
                    if ui
                        .button(RichText::new("Restart and switch").color(t.accent))
                        .clicked()
                    {
                        action = Some(UpdateAction::Switch(v.version.clone(), restore));
                        pending = None;
                    }
                } else if ui
                    .add_enabled(
                        busy.is_none() && !up.state.requests_blocked,
                        Button::new(if older {
                            "Roll back"
                        } else {
                            "Use this version"
                        }),
                    )
                    .clicked()
                {
                    pending = Some(v.version.clone());
                }
            },
        );
    }
    ui.data_mut(|d| {
        d.insert_temp(restore_id, restore);
        d.insert_temp(pending_id, pending);
    });
    action
}
