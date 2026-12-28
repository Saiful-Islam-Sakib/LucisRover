//! Plugins in the app: the enabled set, running script actions, the WebAssembly column cache,
//! preview hand-off and the sample installer. The core lives in `lucis-rover-plugins`.

use eframe::egui::{self, Key, KeyboardShortcut, Modal, Modifiers, RichText};
use lucis_rover_plugins as mp;

use crate::theme::{Theme, glyph};

use crate::services::plugins::*;
pub(crate) use crate::services::plugins::{ActionRef, ColRef, all_columns, columns_for};

pub(crate) use super::state::PluginState;

pub(crate) struct MenuItem {
    pub r: ActionRef,
    pub title: String,
    pub icon: char,
    pub plugin_name: String,
    pub shortcut: Option<KeyboardShortcut>,
}

pub(crate) fn icon_of(name: Option<&str>) -> char {
    match name.unwrap_or_default() {
        "code" => glyph::CODE,
        "copy" => glyph::COPY,
        "image" | "picture" => glyph::PICTURE,
        "terminal" => glyph::TERMINAL,
        "folder" => glyph::FOLDER,
        "search" => glyph::SEARCH,
        "zip" | "archive" => glyph::ZIP,
        "share" => glyph::SHARE,
        "settings" => glyph::SETTINGS,
        "sync" => glyph::SYNC,
        "tag" => glyph::TAG,
        "star" => glyph::STAR,
        "globe" | "web" => glyph::GLOBE,
        "document" | "text" => glyph::DOCUMENT,
        "music" => glyph::MUSIC,
        "video" => glyph::VIDEO,
        "rename" => glyph::RENAME,
        "delete" => glyph::DELETE,
        "cloud" => glyph::CLOUD,
        "info" => glyph::INFO,
        _ => glyph::PLUGIN,
    }
}

/// Parses `Ctrl+Alt+V`-style shortcuts.
pub(crate) fn parse_shortcut(s: &str) -> Option<KeyboardShortcut> {
    let mut m = Modifiers::NONE;
    let mut key = None;
    for part in s.split('+').map(str::trim) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => m |= Modifiers::COMMAND,
            "alt" => m |= Modifiers::ALT,
            "shift" => m |= Modifiers::SHIFT,
            p => key = Key::from_name(p).or_else(|| Key::from_name(&p.to_ascii_uppercase())),
        }
    }
    let key = key?;
    // Plain letters would fire while typing in the list's type-ahead.
    (m.command
        || m.alt
        || matches!(
            key,
            Key::F1
                | Key::F2
                | Key::F3
                | Key::F4
                | Key::F5
                | Key::F6
                | Key::F7
                | Key::F8
                | Key::F9
                | Key::F10
                | Key::F11
                | Key::F12
        ))
    .then_some(KeyboardShortcut::new(m, key))
}

/// Actions offered at `place`. With `items`, only those that apply to them.
pub(crate) fn menu_items(
    plugins: &Snapshot,
    place: mp::Place,
    items: Option<&[mp::Item]>,
) -> Vec<MenuItem> {
    let mut out = Vec::new();
    for p in plugins.iter() {
        let Some(m) = p.ok() else { continue };
        for a in &m.actions {
            if !a.show.contains(&place) {
                continue;
            }
            if let Some(items) = items
                && !mp::applies(a, items)
            {
                continue;
            }
            out.push(MenuItem {
                r: ActionRef {
                    plugin: m.id.clone(),
                    action: a.id.clone(),
                },
                title: a.title.clone(),
                icon: icon_of(a.icon.as_deref()),
                plugin_name: m.name.clone(),
                shortcut: a.shortcut.as_deref().and_then(parse_shortcut),
            });
        }
    }
    out
}

/// Every action with a shortcut.
pub(crate) fn shortcuts(plugins: &Snapshot) -> Vec<(ActionRef, KeyboardShortcut)> {
    let mut out = Vec::new();
    for p in plugins.iter() {
        let Some(m) = p.ok() else { continue };
        for a in &m.actions {
            if let Some(sc) = a.shortcut.as_deref().and_then(parse_shortcut) {
                out.push((
                    ActionRef {
                        plugin: m.id.clone(),
                        action: a.id.clone(),
                    },
                    sc,
                ));
            }
        }
    }
    out
}

pub(super) enum DialogAction {
    Cancel,
    Continue,
}

pub(super) fn show(ctx: &egui::Context, plugins: &PluginState) -> Option<DialogAction> {
    let Some(c) = &plugins.confirm else {
        return None;
    };
    let t = Theme::get(ctx);
    let mut go = ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
    let mut close = false;
    let r = Modal::new(egui::Id::unique("plugin-confirm")).show(ctx, |ui| {
        ui.set_width(380.0);
        ui.heading(&c.action.title);
        ui.add_space(6.0);
        ui.label(RichText::new(&c.text).color(t.muted));
        ui.add_space(16.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if crate::ui::widgets::ghost_button(
                ui,
                &t,
                Some(crate::theme::glyph::CLOSE),
                "Cancel",
                false,
            )
            .clicked()
            {
                close = true;
            }
            ui.add_space(6.0);
            if crate::ui::widgets::primary_button(ui, &t, glyph::CHECK, "Continue").clicked() {
                go = true;
            }
        });
    });

    if close || r.should_close() {
        Some(DialogAction::Cancel)
    } else if go {
        Some(DialogAction::Continue)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shortcuts() {
        let s = parse_shortcut("Ctrl+Alt+V").unwrap();
        assert!(s.modifiers.command && s.modifiers.alt);
        assert_eq!(s.logical_key, Key::V);
        assert_eq!(parse_shortcut("shift+f7").unwrap().logical_key, Key::F7);
        assert!(parse_shortcut("V").is_none(), "plain letters are refused");
        assert!(parse_shortcut("Ctrl+Nope").is_none());
    }
}
