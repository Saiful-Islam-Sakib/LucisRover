//! Plugins in the app: the enabled set, running script actions, the WebAssembly column cache,
//! preview hand-off and the sample installer. The core lives in `lucis-rover-plugins`.

use std::path::PathBuf;

use eframe::egui::{self, Key, KeyboardShortcut, Modal, Modifiers, RichText};
use lucis_rover_plugins as mp;

use crate::{
    app::{App, Msg},
    theme::{Theme, glyph},
};

use crate::services::plugins::*;
pub(crate) use crate::services::plugins::{ActionRef, ColRef, all_columns, columns_for};

use super::state::*;
pub(crate) use super::state::{PluginDone, PluginState};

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
pub(crate) fn menu_items(place: mp::Place, items: Option<&[mp::Item]>) -> Vec<MenuItem> {
    let mut out = Vec::new();
    for p in active().iter() {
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
pub(crate) fn shortcuts() -> Vec<(ActionRef, KeyboardShortcut)> {
    let mut out = Vec::new();
    for p in active().iter() {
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

/// What the Settings page asked for.
pub(crate) enum PageAction {
    OpenFolder,
    Reload,
    InstallSamples,
}

impl App {
    pub(crate) fn plugins_scan(&mut self) {
        self.plugins.scan();
        self.plugins_sync();
    }

    /// Publishes the enabled set after a scan or a settings change.
    pub(crate) fn plugins_sync(&mut self) {
        self.plugins.sync(&self.settings.plugins_enabled);
    }

    pub(crate) fn plugin_page_action(&mut self, a: PageAction) {
        match a {
            PageAction::OpenFolder => {
                if let Some(d) = plugins_dir() {
                    let _ = std::fs::create_dir_all(&d);
                    self.settings_open = false;
                    self.open_tab(self.active, d, true);
                }
            }
            PageAction::Reload => {
                self.plugins_scan();
                let bad = self
                    .plugins
                    .all
                    .iter()
                    .filter(|p| p.error.is_some())
                    .count();
                self.notify(match (self.plugins.all.len(), bad) {
                    (0, _) => "No plugins found.".to_owned(),
                    (n, 0) => format!("Found {n} plugins."),
                    (n, b) => format!("Found {n} plugins; {b} can't be loaded."),
                });
            }
            PageAction::InstallSamples => match install_samples() {
                Ok(ids) => {
                    for id in ids {
                        if !self.settings.plugins_enabled.contains(&id) {
                            self.settings.plugins_enabled.push(id);
                        }
                    }
                    self.plugins_scan();
                    self.notify("Installed and turned on the sample plugins.");
                }
                Err(e) => self.notify(format!("Couldn't install the samples: {e}")),
            },
        }
    }

    /// Items an action started from `place` works on: the selection, or the current folder
    /// when nothing is selected (always the folder for the background menu).
    fn plugin_items(&self, s: usize, place: mp::Place) -> Vec<mp::Item> {
        let sel: Vec<mp::Item> = if place == mp::Place::Background {
            Vec::new()
        } else {
            self.pane(s)
                .selected_entries()
                .map(|e| mp::Item {
                    path: e.path.clone(),
                    is_dir: e.is_dir,
                })
                .collect()
        };
        if !sel.is_empty() || place == mp::Place::Context {
            return sel;
        }
        self.current(s)
            .map(|d| {
                vec![mp::Item {
                    path: d,
                    is_dir: true,
                }]
            })
            .unwrap_or_default()
    }

    pub(crate) fn run_plugin(&mut self, r: &ActionRef, place: mp::Place) {
        let s = self.active;
        let plugins = active();
        let found = plugins.iter().find_map(|p| {
            let m = p.ok().filter(|m| m.id == r.plugin)?;
            let a = m.actions.iter().find(|a| a.id == r.action)?;
            Some((p.dir.clone(), a.clone()))
        });
        let Some((plugin_dir, action)) = found else {
            self.notify("That plugin isn't turned on any more.");
            return;
        };
        let Some(dir) = self.current(s) else {
            self.notify(format!("{} needs a folder.", action.title));
            return;
        };
        let mut items = self.plugin_items(s, place);
        if action.targets == mp::Targets::None {
            items.clear();
        }
        if !mp::applies(&action, &items) {
            self.notify(format!(
                "{} doesn't work on {}.",
                action.title,
                if items.is_empty() {
                    "nothing selected".to_owned()
                } else {
                    "the selected items".to_owned()
                }
            ));
            return;
        }
        if let Some(text) = &action.confirm {
            self.plugins.confirm = Some(Confirm {
                text: text.replace("{count}", &items.len().max(1).to_string()),
                action,
                plugin_dir,
                items,
                dir,
            });
            return;
        }
        self.start_plugin(action, plugin_dir, items, dir);
    }

    fn start_plugin(
        &mut self,
        action: mp::Action,
        plugin_dir: PathBuf,
        items: Vec<mp::Item>,
        dir: PathBuf,
    ) {
        let runs = mp::plan(&action, &items, &dir, &plugin_dir);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let result = execute(&runs, action.window);
            let done = PluginDone {
                title: action.title.clone(),
                result,
                output: action.output,
                refresh: action.refresh.then_some(dir),
            };
            let _ = tx.send(Msg::PluginDone(Box::new(done)));
            ctx.request_repaint();
        });
    }

    pub(crate) fn plugin_done(&mut self, d: PluginDone) {
        match d.result {
            Ok(out) => match d.output {
                mp::Output::None => {}
                mp::Output::Notify => {
                    let line = out.lines().map(str::trim).find(|l| !l.is_empty());
                    self.notify(
                        line.map(str::to_owned)
                            .unwrap_or(format!("{} finished.", d.title)),
                    );
                }
                mp::Output::Clipboard => {
                    let text = out.trim_end();
                    if text.is_empty() {
                        self.notify(format!("{} gave no output.", d.title));
                    } else {
                        self.ctx.copy_text(text.to_owned());
                        let first = text.lines().next().unwrap_or_default();
                        let short: String = first.chars().take(48).collect();
                        let more = if short.len() < first.len() || text.lines().count() > 1 {
                            "…"
                        } else {
                            ""
                        };
                        self.notify(format!("Copied: {short}{more}"));
                    }
                }
            },
            Err(e) => self.notify(format!("{} failed: {e}", d.title)),
        }
        if let Some(dir) = d.refresh {
            for s in 0..2 {
                if self.current(s).as_deref() == Some(dir.as_path()) {
                    self.sides[s].tabs.active_mut().pane.refresh();
                }
            }
        }
    }

    pub(crate) fn plugin_dialogs(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.plugins.confirm else {
            return;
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
                if crate::ui::widgets::ghost_button(ui, &t, None, "Cancel", false).clicked() {
                    close = true;
                }
                ui.add_space(6.0);
                if crate::ui::widgets::primary_button(ui, &t, glyph::CHECK, "Continue").clicked() {
                    go = true;
                }
            });
        });
        if close || r.should_close() {
            self.plugins.confirm = None;
        } else if go && let Some(c) = self.plugins.confirm.take() {
            self.start_plugin(c.action, c.plugin_dir, c.items, c.dir);
        }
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
