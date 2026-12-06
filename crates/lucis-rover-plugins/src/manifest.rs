//! `plugin.toml`: what a plugin adds (actions, previews, columns) and how to run it.

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub author: String,
    /// WebAssembly module (relative to the plugin folder) that serves previews and columns.
    #[serde(default)]
    pub wasm: Option<String>,
    #[serde(default, rename = "action")]
    pub actions: Vec<Action>,
    #[serde(default, rename = "preview")]
    pub previews: Vec<Preview>,
    #[serde(default, rename = "column")]
    pub columns: Vec<Column>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
    pub id: String,
    pub title: String,
    /// Icon name, e.g. "code", "copy", "image"; see `ICONS` in the app.
    #[serde(default)]
    pub icon: Option<String>,
    /// Program to start (searched on PATH, or relative to the plugin folder).
    #[serde(default)]
    pub run: Option<String>,
    /// PowerShell script (relative to the plugin folder), run with `-File`.
    #[serde(default)]
    pub powershell: Option<String>,
    /// Arguments; `{paths}` alone expands to one argument per item. Default: `["{paths}"]`.
    #[serde(default)]
    pub args: Option<Vec<String>>,
    #[serde(default = "default_show")]
    pub show: Vec<Place>,
    #[serde(default)]
    pub shortcut: Option<String>,
    #[serde(default)]
    pub targets: Targets,
    /// Only for items with these extensions (lower case, no dot); empty = any.
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub mode: Mode,
    /// Show the program's console window instead of capturing its output.
    #[serde(default)]
    pub window: bool,
    /// Refresh the folder when the program ends.
    #[serde(default)]
    pub refresh: bool,
    /// Ask first; `{count}` is replaced by the number of items.
    #[serde(default)]
    pub confirm: Option<String>,
    #[serde(default)]
    pub output: Output,
}

fn default_show() -> Vec<Place> {
    vec![Place::Context, Place::Palette]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    /// Right-click menu of items.
    Context,
    /// Right-click menu of the folder background.
    Background,
    Palette,
    Toolbar,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Targets {
    Files,
    Folders,
    #[default]
    Any,
    /// Works on the current folder; needs no selection.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// One run with every selected item.
    #[default]
    All,
    /// One run per item.
    Each,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Output {
    /// Only errors are reported.
    #[default]
    None,
    /// The first line of output becomes a notification.
    Notify,
    /// The output is copied to the clipboard.
    Clipboard,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
    pub extensions: Vec<String>,
    /// Bytes of the file handed to the module (default 1 MiB, at most 16 MiB).
    #[serde(default)]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Column {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub width: Option<f32>,
    /// Empty = every file (folders never get a value).
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub align: Align,
    /// Bytes of the file handed to the module (default 64 KiB, at most 16 MiB).
    #[serde(default)]
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    #[default]
    Left,
    Right,
}

pub const MAX_INPUT: u64 = 16 * 1024 * 1024;

impl Preview {
    pub fn bytes(&self) -> u64 {
        self.max_bytes.unwrap_or(1024 * 1024).min(MAX_INPUT)
    }
}

impl Column {
    pub fn bytes(&self) -> u64 {
        self.max_bytes.unwrap_or(64 * 1024).min(MAX_INPUT)
    }
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// Lower-cased extension of `name` without the dot.
pub fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => ext.to_ascii_lowercase(),
        _ => String::new(),
    }
}

pub fn ext_matches(list: &[String], name: &str) -> bool {
    if list.is_empty() {
        return true;
    }
    let ext = ext_of(name);
    list.iter()
        .any(|e| e.trim_start_matches('.').eq_ignore_ascii_case(&ext))
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, String> {
        let m: Manifest = toml::from_str(text).map_err(|e| e.to_string())?;
        m.validate()?;
        Ok(m)
    }

    fn validate(&self) -> Result<(), String> {
        if !valid_id(&self.id) {
            return Err(format!(
                "id {:?} must be 1-64 characters: a-z, 0-9, - or _",
                self.id
            ));
        }
        if self.name.trim().is_empty() {
            return Err("name is empty".into());
        }
        let mut seen = std::collections::HashSet::new();
        for a in &self.actions {
            if !valid_id(&a.id) {
                return Err(format!("action id {:?} isn't valid", a.id));
            }
            if !seen.insert(("a", a.id.as_str())) {
                return Err(format!("action id {:?} is used twice", a.id));
            }
            match (&a.run, &a.powershell) {
                (Some(_), None) | (None, Some(_)) => {}
                _ => {
                    return Err(format!(
                        "action {:?} needs exactly one of `run` or `powershell`",
                        a.id
                    ));
                }
            }
            if a.show.is_empty() {
                return Err(format!("action {:?} isn't shown anywhere", a.id));
            }
        }
        for c in &self.columns {
            if !valid_id(&c.id) {
                return Err(format!("column id {:?} isn't valid", c.id));
            }
            if !seen.insert(("c", c.id.as_str())) {
                return Err(format!("column id {:?} is used twice", c.id));
            }
        }
        if (!self.previews.is_empty() || !self.columns.is_empty()) && self.wasm.is_none() {
            return Err("previews and columns need a `wasm` module".into());
        }
        if self.previews.iter().any(|p| p.extensions.is_empty()) {
            return Err("each [[preview]] needs a list of extensions".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_full_manifest() {
        let m = Manifest::parse(
            r#"
id = "demo"
name = "Demo"
wasm = "demo.wasm"

[[action]]
id = "open"
title = "Open in Demo"
run = "demo.exe"
show = ["context", "toolbar"]
targets = "files"
extensions = ["png"]
mode = "each"
output = "clipboard"

[[preview]]
extensions = ["bin"]

[[column]]
id = "size"
title = "Pixels"
align = "right"
"#,
        )
        .unwrap();
        assert_eq!(m.actions[0].show, [Place::Context, Place::Toolbar]);
        assert_eq!(m.actions[0].mode, Mode::Each);
        assert_eq!(m.columns[0].align, Align::Right);
        assert_eq!(m.previews[0].bytes(), 1024 * 1024);
    }

    #[test]
    fn rejects_bad_manifests() {
        let bad = [
            "id = \"Bad Id\"\nname = \"x\"",
            "id = \"x\"\nname = \"x\"\n[[action]]\nid = \"a\"\ntitle = \"t\"",
            "id = \"x\"\nname = \"x\"\n[[column]]\nid = \"c\"\ntitle = \"t\"",
            "id = \"x\"\nname = \"x\"\nunknown = 1",
        ];
        for b in bad {
            assert!(Manifest::parse(b).is_err(), "{b}");
        }
    }

    #[test]
    fn matches_extensions() {
        let l = vec!["PNG".to_owned(), ".jpg".to_owned()];
        assert!(ext_matches(&l, "a.png"));
        assert!(ext_matches(&l, "b.JPG"));
        assert!(!ext_matches(&l, "c.gif"));
        assert!(!ext_matches(&l, ".png"));
        assert!(ext_matches(&[], "anything"));
    }
}
