//! Settings pages/keyboard.

use super::super::widgets::{section, shown};
use crate::settings::Settings;
use crate::theme::{self, Theme, glyph};
use eframe::egui::{self, Align, Button, Layout, RichText, Ui};

// ---- keyboard shortcuts ---------------------------------------------------------------

/// State of the Keyboard shortcuts page.
#[derive(Default)]
pub(crate) struct ShortcutEdit {
    /// Command waiting for a key press.
    pub capturing: Option<crate::commands::Cmd>,
    /// (command, chord, the command that has it now), waiting for "Move it here".
    pub(in crate::features::settings) pending: Option<(
        crate::commands::Cmd,
        egui::KeyboardShortcut,
        crate::commands::Cmd,
    )>,
    /// Why the last chord was refused, shown under its command.
    pub(in crate::features::settings) message: Option<(crate::commands::Cmd, String)>,
}

pub(in crate::features::settings) fn plugin_shortcuts(
    plugins: &crate::services::plugins::Snapshot,
) -> Vec<(String, egui::KeyboardShortcut)> {
    crate::plugins_ui::shortcuts(plugins)
        .into_iter()
        .map(|(r, sc)| (format!("{} › {}", r.plugin, r.action), sc))
        .collect()
}

pub(in crate::features::settings) fn set_keys(
    s: &mut Settings,
    cmd: crate::commands::Cmd,
    keys: &[egui::KeyboardShortcut],
) {
    use crate::keymap::{cmd_id, same, to_text};
    let defaults = crate::commands::info(cmd).keys;
    let is_default =
        keys.len() == defaults.len() && keys.iter().zip(defaults).all(|(a, b)| same(a, b));
    if is_default {
        s.shortcuts.remove(&cmd_id(cmd));
    } else {
        s.shortcuts
            .insert(cmd_id(cmd), keys.iter().map(to_text).collect());
    }
}

pub(in crate::features::settings) fn current_keys(
    s: &Settings,
    cmd: crate::commands::Cmd,
) -> Vec<egui::KeyboardShortcut> {
    crate::keymap::Keymap::new(&s.shortcuts).keys(cmd).to_vec()
}

/// Moves `sc` to `cmd`, taking it from whichever command had it.
pub(in crate::features::settings) fn assign(
    s: &mut Settings,
    cmd: crate::commands::Cmd,
    sc: egui::KeyboardShortcut,
) {
    let km = crate::keymap::Keymap::new(&s.shortcuts);
    if let Some(other) = km.owner(&sc, cmd) {
        let rest: Vec<_> = km
            .keys(other)
            .iter()
            .filter(|k| !crate::keymap::same(k, &sc))
            .copied()
            .collect();
        set_keys(s, other, &rest);
    }
    let mut keys = current_keys(s, cmd);
    if !keys.iter().any(|k| crate::keymap::same(k, &sc)) {
        keys.push(sc);
    }
    set_keys(s, cmd, &keys);
}

/// Records the next key press for the command being edited.
pub(in crate::features::settings) fn capture_shortcut(
    ctx: &egui::Context,
    s: &mut Settings,
    edit: &mut ShortcutEdit,
    plugins: &[(String, egui::KeyboardShortcut)],
) {
    let Some(cmd) = edit.capturing else { return };
    let pressed = ctx.input_mut(|i| {
        let mut found = None;
        i.events.retain(|e| match e {
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => {
                if found.is_none() {
                    // With Shift, the logical key may be a symbol ("@" for 2): use the key's
                    // position instead.
                    let key = if modifiers.shift {
                        physical_key.unwrap_or(*key)
                    } else {
                        *key
                    };
                    found = Some((key, *modifiers));
                }
                false
            }
            egui::Event::Key { .. } | egui::Event::Text(_) => false,
            _ => true,
        });
        found
    });
    let Some((key, m)) = pressed else { return };
    edit.capturing = None;
    if key == egui::Key::Escape && !m.ctrl && !m.command && !m.shift && !m.alt {
        return;
    }
    let sc = crate::keymap::chord(m.ctrl || m.command, m.shift, m.alt, key);
    let km = crate::keymap::Keymap::new(&s.shortcuts);
    if km.keys(cmd).iter().any(|k| crate::keymap::same(k, &sc)) {
        return;
    }
    match crate::keymap::check(&km, cmd, &sc, plugins) {
        None => {
            let mut keys = current_keys(s, cmd);
            keys.push(sc);
            set_keys(s, cmd, &keys);
            edit.message = None;
        }
        Some(crate::keymap::Problem::Taken(other)) => {
            edit.pending = Some((cmd, sc, other));
            edit.message = None;
        }
        Some(p) => edit.message = Some((cmd, p.message(&sc))),
    }
}

pub(in crate::features::settings) fn keyboard(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    edit: &mut ShortcutEdit,
) {
    use crate::keymap::{Keymap, to_text};
    let km = Keymap::new(&s.shortcuts);
    if shown(
        ui,
        t,
        "keyboard shortcuts keys hotkeys change reset conflicts fixed ctrl 1 9 tabs bookmarks",
    ) {
        ui.label(
            RichText::new(
                "Click + to record a new shortcut, or a shortcut to remove it. Keys Windows \
                 reserves (Alt+F4, Alt+Tab, Ctrl+Esc…), keys text boxes need, and fixed keys \
                 are refused: Ctrl+1…9 switch tabs, Ctrl+Alt+1…9 open bookmarks, Alt+Shift+1…9 \
                 open workspaces, and arrows, Enter, Backspace and Esc work the file list.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add_space(4.0);
        for (sc, cmds) in km.clashes() {
            let names: Vec<&str> = cmds
                .iter()
                .map(|c| crate::commands::info(*c).label)
                .collect();
            ui.label(
                RichText::new(format!(
                    "{} is set for {}; only the first one works.",
                    to_text(&sc),
                    names.join(" and ")
                ))
                .size(t.small())
                .color(t.warn),
            );
        }
        if !s.shortcuts.is_empty()
            && crate::ui::widgets::ghost_button(
                ui,
                t,
                Some(glyph::REFRESH),
                "Reset all shortcuts",
                false,
            )
            .clicked()
        {
            s.shortcuts.clear();
            *edit = ShortcutEdit::default();
        }
    }
    section(ui, "Commands", t);
    for (info, keys) in km.iter() {
        let cmd = info.cmd;
        let texts: Vec<String> = keys.iter().map(to_text).collect();
        if !shown(
            ui,
            t,
            &format!("{} {} shortcut", info.label, texts.join(" ")),
        ) {
            continue;
        }
        let changed = s.shortcuts.contains_key(&crate::keymap::cmd_id(cmd));
        let frame = egui::Frame::new()
            .fill(t.card_fill())
            .corner_radius(t.card_radius() as u8)
            .inner_margin(egui::Margin::symmetric(14, 6));
        frame.show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new(info.label).color(t.text));
                if changed {
                    ui.label(RichText::new("changed").size(t.small()).color(t.accent));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if changed
                        && theme::icon_button(ui, glyph::REFRESH, true)
                            .on_hover_text("Back to the default")
                            .clicked()
                    {
                        s.shortcuts.remove(&crate::keymap::cmd_id(cmd));
                        edit.message = None;
                    }
                    if edit.capturing == Some(cmd) {
                        ui.label(
                            RichText::new("Press a shortcut… (Esc cancels)")
                                .size(t.small())
                                .color(t.accent),
                        );
                    } else if crate::theme::icon_button_sized(
                        ui,
                        crate::theme::glyph::ADD,
                        true,
                        26.0,
                        12.0,
                    )
                    .on_hover_text("Add a shortcut")
                    .clicked()
                    {
                        edit.capturing = Some(cmd);
                        edit.pending = None;
                        edit.message = None;
                    }
                    for (i, text) in texts.iter().enumerate().rev() {
                        if ui
                            .add(Button::new(RichText::new(text).size(t.small() + 1.0)))
                            .on_hover_text("Click to remove")
                            .clicked()
                        {
                            let mut rest = keys.to_vec();
                            rest.remove(i);
                            set_keys(s, cmd, &rest);
                        }
                    }
                });
            });
            if let Some((c, msg)) = &edit.message
                && *c == cmd
            {
                ui.label(RichText::new(msg).size(t.small()).color(t.danger));
            }
            if let Some((c, sc, other)) = edit.pending
                && c == cmd
            {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(crate::keymap::Problem::Taken(other).message(&sc))
                            .size(t.small())
                            .color(t.warn),
                    );
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::PASTE,
                            "Move it here",
                        ))
                        .clicked()
                    {
                        assign(s, cmd, sc);
                        edit.pending = None;
                    }
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::CLOSE,
                            "Cancel",
                        ))
                        .clicked()
                    {
                        edit.pending = None;
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{commands::Cmd, keymap};

    #[test]
    fn moving_a_shortcut_preserves_other_bindings_and_round_trips() {
        let mut settings = Settings::default();
        let shortcut = keymap::chord(false, false, false, egui::Key::F5);
        let other = current_keys(&settings, Cmd::Refresh)
            .into_iter()
            .filter(|key| !keymap::same(key, &shortcut))
            .collect::<Vec<_>>();
        let existing = current_keys(&settings, Cmd::ToggleFavorite);
        assign(&mut settings, Cmd::ToggleFavorite, shortcut);
        let map = keymap::Keymap::new(&settings.shortcuts);
        assert_eq!(map.keys(Cmd::Refresh), other);
        assert!(
            existing
                .iter()
                .all(|key| map.keys(Cmd::ToggleFavorite).contains(key))
        );
        assert_eq!(
            map.owner(&shortcut, Cmd::Refresh),
            Some(Cmd::ToggleFavorite)
        );
        assert!(map.clashes().is_empty());
    }

    #[test]
    fn recording_rejects_windows_chords_and_consumes_text_and_keys() {
        let context = egui::Context::default();
        let mut settings = Settings::default();
        let mut edit = ShortcutEdit {
            capturing: Some(Cmd::ToggleFavorite),
            ..Default::default()
        };
        let input = egui::RawInput {
            events: vec![
                egui::Event::Key {
                    key: egui::Key::F4,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::ALT,
                },
                egui::Event::Text("not a setting edit".into()),
            ],
            ..Default::default()
        };
        let mut output = context.run_ui(input, |ui| {
            let context = ui.ctx();
            capture_shortcut(context, &mut settings, &mut edit, &[]);
            assert!(context.input(|input| {
                input
                    .events
                    .iter()
                    .all(|event| !matches!(event, egui::Event::Key { .. } | egui::Event::Text(_)))
            }));
        });
        output.textures_delta.clear();
        assert!(edit.capturing.is_none() && edit.pending.is_none());
        assert!(edit.message.is_some());
        assert!(settings.shortcuts.is_empty());
    }
}
