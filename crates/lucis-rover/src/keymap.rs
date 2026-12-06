//! The live keymap: the default shortcuts in [`COMMANDS`] plus the user's changes from Settings
//! (`settings.shortcuts`), exact chord matching, and the checks run before a shortcut is assigned.

use std::collections::BTreeMap;
use std::sync::Arc;

use egui::{Event, InputState, Key, KeyboardShortcut, Modifiers};

use crate::commands::{COMMANDS, Cmd, CmdInfo};

/// Stable name of a command in `settings.shortcuts`.
pub fn cmd_id(cmd: Cmd) -> String {
    format!("{cmd:?}")
}

/// Ctrl, Shift, Alt. On Windows egui sets both `ctrl` and `command` for Ctrl.
fn norm(m: Modifiers) -> (bool, bool, bool) {
    (m.ctrl || m.command, m.shift, m.alt)
}

pub fn chord(ctrl: bool, shift: bool, alt: bool, key: Key) -> KeyboardShortcut {
    let mut m = Modifiers::NONE;
    if ctrl {
        m |= Modifiers::COMMAND;
    }
    if shift {
        m |= Modifiers::SHIFT;
    }
    if alt {
        m |= Modifiers::ALT;
    }
    KeyboardShortcut::new(m, key)
}

/// Same key and exactly the same modifiers.
pub fn same(a: &KeyboardShortcut, b: &KeyboardShortcut) -> bool {
    a.logical_key == b.logical_key && norm(a.modifiers) == norm(b.modifiers)
}

/// "Ctrl+Shift+P", the form saved in settings.
pub fn to_text(sc: &KeyboardShortcut) -> String {
    let (ctrl, shift, alt) = norm(sc.modifiers);
    let mut s = String::new();
    for (on, name) in [(ctrl, "Ctrl+"), (shift, "Shift+"), (alt, "Alt+")] {
        if on {
            s.push_str(name);
        }
    }
    s.push_str(sc.logical_key.name());
    s
}

pub fn parse(s: &str) -> Option<KeyboardShortcut> {
    let (mods, key) = match s.trim().rsplit_once('+') {
        Some((m, "")) => (m.strip_suffix('+')?, "+"),
        Some((m, k)) => (m, k),
        None => ("", s.trim()),
    };
    let (mut ctrl, mut shift, mut alt) = (false, false, false);
    for part in mods.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "control" => ctrl = true,
            "shift" => shift = true,
            "alt" => alt = true,
            _ => return None,
        }
    }
    let key = Key::from_name(key.trim()).or_else(|| Key::from_name(&key.trim().to_uppercase()))?;
    Some(chord(ctrl, shift, alt, key))
}

/// Shortcuts per command, in [`COMMANDS`] order.
pub struct Keymap {
    keys: Vec<Vec<KeyboardShortcut>>,
}

impl Keymap {
    pub fn new(changes: &BTreeMap<String, Vec<String>>) -> Self {
        let keys = COMMANDS
            .iter()
            .map(|c| match changes.get(&cmd_id(c.cmd)) {
                Some(list) => list.iter().filter_map(|s| parse(s)).collect(),
                None => c.keys.to_vec(),
            })
            .collect();
        Self { keys }
    }

    pub fn keys(&self, cmd: Cmd) -> &[KeyboardShortcut] {
        COMMANDS
            .iter()
            .position(|c| c.cmd == cmd)
            .map_or(&[], |i| &self.keys[i])
    }

    pub fn iter(&self) -> impl Iterator<Item = (&'static CmdInfo, &[KeyboardShortcut])> {
        COMMANDS.iter().zip(self.keys.iter().map(Vec::as_slice))
    }

    /// The command (other than `except`) that already uses `sc`.
    pub fn owner(&self, sc: &KeyboardShortcut, except: Cmd) -> Option<Cmd> {
        self.iter()
            .find(|(c, keys)| c.cmd != except && keys.iter().any(|k| same(k, sc)))
            .map(|(c, _)| c.cmd)
    }

    /// Chords given to more than one command (possible after editing the settings file).
    pub fn clashes(&self) -> Vec<(KeyboardShortcut, Vec<Cmd>)> {
        let mut out: Vec<(KeyboardShortcut, Vec<Cmd>)> = Vec::new();
        for (c, keys) in self.iter() {
            for k in keys {
                match out.iter_mut().find(|(o, _)| same(o, k)) {
                    Some((_, cmds)) if !cmds.contains(&c.cmd) => cmds.push(c.cmd),
                    Some(_) => {}
                    None => out.push((*k, vec![c.cmd])),
                }
            }
        }
        out.retain(|(_, cmds)| cmds.len() > 1);
        out
    }
}

fn slot() -> egui::Id {
    egui::Id::unique("lucis-rover-keymap")
}

pub fn install(ctx: &egui::Context, keymap: Keymap) {
    ctx.data_mut(|d| d.insert_temp(slot(), Arc::new(keymap)));
}

pub fn get(ctx: &egui::Context) -> Arc<Keymap> {
    ctx.data(|d| d.get_temp(slot()))
        .unwrap_or_else(|| Arc::new(Keymap::new(&BTreeMap::new())))
}

/// Consumes a press of exactly `sc` (extra modifiers don't match, unlike egui's own check).
pub fn consume(i: &mut InputState, sc: &KeyboardShortcut) -> bool {
    let mut hit = false;
    i.events.retain(|e| {
        let is = !hit
            && matches!(e, Event::Key { key, physical_key, pressed: true, modifiers, .. }
                if (*key == sc.logical_key || *physical_key == Some(sc.logical_key))
                    && norm(*modifiers) == norm(sc.modifiers));
        hit |= is;
        !is
    });
    hit
}

/// Why a chord can't be given to a command.
#[derive(Debug, Clone, PartialEq)]
pub enum Problem {
    /// Windows handles it before any app sees it, or it's a system convention.
    Windows(&'static str),
    /// The file manager uses it for something that can't be changed.
    Fixed(String),
    /// A plain letter or digit would fire while typing to jump to a name.
    NeedsModifier,
    /// The command also works in text boxes, which need this key for editing.
    Typing,
    /// Another command has it; it can be moved here.
    Taken(Cmd),
    /// An enabled plugin uses it.
    Plugin(String),
}

impl Problem {
    pub fn message(&self, sc: &KeyboardShortcut) -> String {
        let k = to_text(sc);
        match self {
            Problem::Windows(why) => format!("{k} is reserved by Windows: it {why}."),
            Problem::Fixed(why) => format!("{k} is already used to {why}."),
            Problem::NeedsModifier => format!(
                "{k} would fire while typing a name to jump to it. Add Ctrl or Alt, or use a \
                 function key."
            ),
            Problem::Typing => {
                format!("{k} is needed for editing text, and this command also works while typing.")
            }
            Problem::Taken(cmd) => format!(
                "{k} is already the shortcut for \"{}\".",
                crate::commands::info(*cmd).label
            ),
            Problem::Plugin(name) => format!("{k} is used by the plugin action \"{name}\"."),
        }
    }
}

const DIGITS: [Key; 9] = [
    Key::Num1,
    Key::Num2,
    Key::Num3,
    Key::Num4,
    Key::Num5,
    Key::Num6,
    Key::Num7,
    Key::Num8,
    Key::Num9,
];

fn windows_reserved(c: (bool, bool, bool), key: Key) -> Option<&'static str> {
    Some(match (c, key) {
        ((false, _, true), Key::F4) => "closes the window",
        ((_, _, true), Key::Tab) => "switches between apps",
        ((false, _, true), Key::Escape) => "cycles through windows",
        ((true, false, false), Key::Escape) => "opens Start",
        ((true, true, false), Key::Escape) => "opens Task Manager",
        ((true, _, true), Key::Delete) => "opens the security screen",
        ((false, false, true), Key::Space) => "opens the window menu",
        ((false, false, false), Key::F10) => "activates the menu bar",
        _ => return None,
    })
}

fn fixed(c: (bool, bool, bool), key: Key) -> Option<String> {
    let (ctrl, shift, alt) = c;
    if let Some(n) = DIGITS.iter().position(|d| *d == key) {
        let n = n + 1;
        match c {
            (true, false, false) => return Some(format!("switch to tab {n}")),
            (true, false, true) => return Some(format!("open bookmark {n}")),
            (false, true, true) => return Some(format!("open workspace {n}")),
            _ => {}
        }
    }
    let why = match key {
        Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight | Key::Home | Key::End
            if !alt =>
        {
            "move through the file list"
        }
        Key::PageUp | Key::PageDown if !ctrl && !alt => "move through the file list",
        Key::Enter if !ctrl && !shift && !alt => "open the selected item",
        Key::Backspace if !ctrl && !shift && !alt => "go back",
        Key::Escape => "close dialogs and clear the selection",
        Key::Tab if !ctrl => "move keyboard focus",
        Key::Space if ctrl && !shift && !alt => "tick or untick the item under the cursor",
        _ => return None,
    };
    Some(why.to_owned())
}

fn function_key(key: Key) -> bool {
    key.name()
        .strip_prefix('F')
        .is_some_and(|n| n.parse::<u8>().is_ok())
}

fn editing_key(c: (bool, bool, bool), key: Key) -> bool {
    let (ctrl, _, alt) = c;
    if alt {
        return false;
    }
    if ctrl {
        matches!(
            key,
            Key::A
                | Key::C
                | Key::V
                | Key::X
                | Key::Z
                | Key::Y
                | Key::ArrowLeft
                | Key::ArrowRight
                | Key::Home
                | Key::End
                | Key::Backspace
                | Key::Delete
                | Key::Insert
        )
    } else {
        !function_key(key) && !matches!(key, Key::BrowserBack | Key::BrowserForward)
    }
}

/// Checks `sc` for `cmd`; `None` means it can be assigned. `plugins` are enabled plugin
/// actions' names and shortcuts.
pub fn check(
    keymap: &Keymap,
    cmd: Cmd,
    sc: &KeyboardShortcut,
    plugins: &[(String, KeyboardShortcut)],
) -> Option<Problem> {
    let c = norm(sc.modifiers);
    let key = sc.logical_key;
    if let Some(why) = windows_reserved(c, key) {
        return Some(Problem::Windows(why));
    }
    if let Some(why) = fixed(c, key) {
        return Some(Problem::Fixed(why));
    }
    let (ctrl, _, alt) = c;
    let plain_ok = function_key(key)
        || matches!(
            key,
            Key::Delete | Key::Insert | Key::Space | Key::BrowserBack | Key::BrowserForward
        );
    if !ctrl && !alt && !plain_ok {
        return Some(Problem::NeedsModifier);
    }
    if crate::commands::info(cmd).global && editing_key(c, key) {
        return Some(Problem::Typing);
    }
    if let Some((name, _)) = plugins.iter().find(|(_, k)| same(k, sc)) {
        return Some(Problem::Plugin(name.clone()));
    }
    keymap.owner(sc, cmd).map(Problem::Taken)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_valid_and_unique() {
        let km = Keymap::new(&BTreeMap::new());
        assert!(km.clashes().is_empty(), "{:?}", km.clashes());
        for (c, keys) in km.iter() {
            for k in keys {
                assert_eq!(
                    check(&km, c.cmd, k, &[]),
                    None,
                    "{:?} {}",
                    c.cmd,
                    to_text(k)
                );
            }
        }
    }

    #[test]
    fn text_round_trips() {
        for s in [
            "Ctrl+Shift+P",
            "Ctrl+Plus",
            "Alt+F4",
            "F3",
            "Ctrl+2",
            "Ctrl+Shift+Alt+K",
        ] {
            assert_eq!(to_text(&parse(s).unwrap()), s);
        }
        assert_eq!(parse("ctrl++"), Some(chord(true, false, false, Key::Plus)));
        assert!(parse("Hyper+K").is_none());
    }

    #[test]
    fn checks() {
        let mut changes = BTreeMap::new();
        changes.insert(cmd_id(Cmd::Duplicate), vec!["Ctrl+K".to_owned()]);
        let km = Keymap::new(&changes);
        let p = |s| check(&km, Cmd::Rename, &parse(s).unwrap(), &[]);
        assert!(matches!(p("Alt+F4"), Some(Problem::Windows(_))));
        assert!(matches!(p("Ctrl+3"), Some(Problem::Fixed(_))));
        assert_eq!(p("K"), Some(Problem::NeedsModifier));
        assert_eq!(p("Ctrl+K"), Some(Problem::Taken(Cmd::Duplicate)));
        assert_eq!(p("Ctrl+Shift+K"), None);
        // Global commands can't take text-editing keys.
        let g = check(&km, Cmd::Refresh, &parse("Ctrl+X").unwrap(), &[]);
        assert_eq!(g, Some(Problem::Typing));
        let plug = [("Hash".to_owned(), parse("Ctrl+J").unwrap())];
        assert!(matches!(
            check(&km, Cmd::Rename, &parse("Ctrl+J").unwrap(), &plug),
            Some(Problem::Plugin(_))
        ));
        // A cleared command has no keys.
        changes.insert(cmd_id(Cmd::Refresh), vec![]);
        assert!(Keymap::new(&changes).keys(Cmd::Refresh).is_empty());
    }
}
