//! Plugins in the app: the enabled set, running script actions, the WebAssembly column cache,
//! preview hand-off and the sample installer. The core lives in `lucis-rover-plugins`.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock},
    time::SystemTime,
};

use eframe::egui::{self, Key, KeyboardShortcut, Modal, Modifiers, RichText};
use lucis_rover_core::entry::Entry;
use lucis_rover_plugins as mp;

use crate::{
    app::{App, Msg},
    session::Session,
    theme::{Theme, glyph},
};

/// Enabled, working plugins; read from preview threads too.
fn active_lock() -> &'static RwLock<Arc<Vec<mp::Plugin>>> {
    static ACTIVE: OnceLock<RwLock<Arc<Vec<mp::Plugin>>>> = OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

pub(crate) fn active() -> Arc<Vec<mp::Plugin>> {
    active_lock().read().map(|a| a.clone()).unwrap_or_default()
}

pub(crate) fn plugins_dir() -> Option<PathBuf> {
    Session::dir().map(|d| d.join("plugins"))
}

/// Which action of which plugin.
#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) struct ActionRef {
    pub plugin: String,
    pub action: String,
}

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

// ---- previews --------------------------------------------------------------------------

/// A plugin's preview of a file, if an enabled plugin handles its extension.
pub(crate) fn preview_for(path: &Path) -> Option<(String, Result<mp::PreviewOut, String>)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let plugins = active();
    for p in plugins.iter() {
        let (Some(m), Some(w)) = (p.ok(), &p.wasm) else {
            continue;
        };
        let Some(pv) = m
            .previews
            .iter()
            .find(|pv| mp::manifest::ext_matches(&pv.extensions, &name))
        else {
            continue;
        };
        let result = mp::read_prefix(path, pv.bytes())
            .map_err(|e| format!("Couldn't read the file: {e}"))
            .and_then(|data| w.preview(&name, &data));
        return Some((m.name.clone(), result));
    }
    None
}

// ---- columns ---------------------------------------------------------------------------

/// A plugin column shown in Details view.
#[derive(Clone)]
pub(crate) struct ColRef {
    plugins: Arc<Vec<mp::Plugin>>,
    p: usize,
    c: usize,
    pub key: String,
    pub title: String,
    pub width: f32,
    pub right: bool,
}

impl ColRef {
    fn column(&self) -> &mp::Column {
        &self.plugins[self.p]
            .manifest
            .as_ref()
            .expect("ok plugin")
            .columns[self.c]
    }

    pub(crate) fn wants(&self, e: &Entry) -> bool {
        !e.is_dir && mp::manifest::ext_matches(&self.column().extensions, &e.display_name)
    }
}

/// Every column of the enabled plugins: (key, title, shown).
pub(crate) fn all_columns(hidden: &[String]) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for p in active().iter() {
        let Some(m) = p.ok() else { continue };
        for c in &m.columns {
            let key = format!("{}.{}", m.id, c.id);
            let shown = !hidden.contains(&key);
            out.push((key, c.title.clone(), shown));
        }
    }
    out
}

/// Columns to show for a folder: visible ones that apply to at least one listed file.
pub(crate) fn columns_for(
    hidden: &[String],
    entries: &mut dyn Iterator<Item = &Entry>,
) -> Vec<ColRef> {
    let plugins = active();
    let mut cols = Vec::new();
    for (pi, p) in plugins.iter().enumerate() {
        let Some(m) = p.ok() else { continue };
        if p.wasm.is_none() {
            continue;
        }
        for (ci, c) in m.columns.iter().enumerate() {
            let key = format!("{}.{}", m.id, c.id);
            if hidden.contains(&key) {
                continue;
            }
            cols.push(ColRef {
                plugins: plugins.clone(),
                p: pi,
                c: ci,
                key,
                title: c.title.clone(),
                width: c.width.unwrap_or(110.0).clamp(50.0, 400.0),
                right: c.align == mp::Align::Right,
            });
        }
    }
    if cols.is_empty() {
        return cols;
    }
    let mut used = vec![false; cols.len()];
    for e in entries.take(5000) {
        for (i, c) in cols.iter().enumerate() {
            if !used[i] && c.wants(e) {
                used[i] = true;
            }
        }
        if used.iter().all(|u| *u) {
            break;
        }
    }
    let mut i = 0;
    cols.retain(|_| {
        i += 1;
        used[i - 1]
    });
    cols
}

struct Job {
    col: ColRef,
    path: PathBuf,
    name: String,
}

#[derive(Default)]
struct CacheInner {
    /// (column key, path) → (modified time, value; `None` while pending).
    map: HashMap<(String, PathBuf), (Option<SystemTime>, Option<String>)>,
    queue: Vec<Job>,
    working: bool,
}

/// Values of plugin columns, computed on a background thread.
#[derive(Default, Clone)]
pub(crate) struct ColumnCache(Arc<Mutex<CacheInner>>);

const CACHE_MAX: usize = 50_000;
const QUEUE_MAX: usize = 2_000;

impl ColumnCache {
    /// The value for `e`, or `None` while it's being computed.
    pub(crate) fn value(&self, ctx: &egui::Context, col: &ColRef, e: &Entry) -> Option<String> {
        let key = (col.key.clone(), e.path.clone());
        let mut inner = self.0.lock().ok()?;
        if let Some((m, v)) = inner.map.get(&key)
            && *m == e.modified
        {
            return v.clone();
        }
        if inner.map.len() >= CACHE_MAX {
            inner.map.clear();
        }
        inner.map.insert(key, (e.modified, None));
        inner.queue.push(Job {
            col: col.clone(),
            path: e.path.clone(),
            name: e.display_name.clone(),
        });
        if inner.queue.len() > QUEUE_MAX {
            // Oldest requests are for rows long scrolled away.
            let drop: Vec<Job> = inner.queue.drain(..QUEUE_MAX / 2).collect();
            for j in drop {
                inner.map.remove(&(j.col.key, j.path));
            }
        }
        if !inner.working {
            inner.working = true;
            let me = self.clone();
            let ctx = ctx.clone();
            std::thread::spawn(move || me.work(ctx));
        }
        None
    }

    fn work(self, ctx: egui::Context) {
        loop {
            let job = {
                let Ok(mut inner) = self.0.lock() else { return };
                match inner.queue.pop() {
                    Some(j) => j,
                    None => {
                        inner.working = false;
                        return;
                    }
                }
            };
            let col = job.col.column();
            let value = job.col.plugins[job.col.p]
                .wasm
                .as_ref()
                .ok_or_else(String::new)
                .and_then(|w| {
                    let data =
                        mp::read_prefix(&job.path, col.bytes()).map_err(|e| e.to_string())?;
                    w.column(&col.id, &job.name, &data)
                })
                .unwrap_or_default();
            if let Ok(mut inner) = self.0.lock()
                && let Some(slot) = inner.map.get_mut(&(job.col.key.clone(), job.path))
            {
                slot.1 = Some(value);
            }
            ctx.request_repaint();
        }
    }

    pub(crate) fn clear(&self) {
        if let Ok(mut inner) = self.0.lock() {
            inner.map.clear();
            inner.queue.clear();
        }
    }
}

// ---- state and running actions ---------------------------------------------------------

pub(crate) struct PluginDone {
    title: String,
    result: Result<String, String>,
    output: mp::Output,
    refresh: Option<PathBuf>,
}

struct Confirm {
    text: String,
    action: mp::Action,
    plugin_dir: PathBuf,
    items: Vec<mp::Item>,
    dir: PathBuf,
}

#[derive(Default)]
pub(crate) struct PluginState {
    /// Every plugin folder found, usable or not.
    pub all: Vec<mp::Plugin>,
    enabled: Option<Vec<String>>,
    pub columns: ColumnCache,
    confirm: Option<Confirm>,
}

impl PluginState {
    pub(crate) fn modal_open(&self) -> bool {
        self.confirm.is_some()
    }
}

/// What the Settings page asked for.
pub(crate) enum PageAction {
    OpenFolder,
    Reload,
    InstallSamples,
}

const SAMPLES: &[(&str, &str, &[u8])] = &[
    (
        "image-size",
        "plugin.toml",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\image-size\plugin.toml"
        )),
    ),
    (
        "image-size",
        "image_size.wasm",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\image-size\image_size.wasm"
        )),
    ),
    (
        "hex-view",
        "plugin.toml",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\hex-view\plugin.toml"
        )),
    ),
    (
        "hex-view",
        "hex_view.wasm",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\hex-view\hex_view.wasm"
        )),
    ),
    (
        "open-in-vscode",
        "plugin.toml",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\open-in-vscode\plugin.toml"
        )),
    ),
    (
        "copy-sha256",
        "plugin.toml",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\copy-sha256\plugin.toml"
        )),
    ),
    (
        "copy-sha256",
        "hash.ps1",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\copy-sha256\hash.ps1"
        )),
    ),
    (
        "resize-images",
        "plugin.toml",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\resize-images\plugin.toml"
        )),
    ),
    (
        "resize-images",
        "resize.ps1",
        include_bytes!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            r"\..\..\plugins\samples\resize-images\resize.ps1"
        )),
    ),
];

impl App {
    pub(crate) fn plugins_scan(&mut self) {
        self.plugins.all = plugins_dir().map(|d| mp::scan(&d)).unwrap_or_default();
        self.plugins.enabled = None;
        self.plugins_sync();
    }

    /// Publishes the enabled set after a scan or a settings change.
    pub(crate) fn plugins_sync(&mut self) {
        if self.plugins.enabled.as_ref() == Some(&self.settings.plugins_enabled) {
            return;
        }
        self.plugins.enabled = Some(self.settings.plugins_enabled.clone());
        let on: Vec<mp::Plugin> = self
            .plugins
            .all
            .iter()
            .filter(|p| p.ok().is_some() && self.settings.plugins_enabled.contains(&p.id()))
            .cloned()
            .collect();
        if let Ok(mut a) = active_lock().write() {
            *a = Arc::new(on);
        }
        self.plugins.columns.clear();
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

/// Runs each process in turn; output is captured unless the action shows a window.
fn execute(runs: &[mp::Run], window: bool) -> Result<String, String> {
    use crate::platform::process::capture;
    use std::time::{Duration, Instant};
    const MAX_OUTPUT: usize = 8 * 1024 * 1024;
    let deadline = Instant::now() + Duration::from_secs(5 * 60);
    let mut all = String::new();
    for run in runs {
        let mut cmd = run.command();
        if window {
            cmd.spawn()
                .map_err(|e| format!("couldn't start {}: {e}", run.program.display()))?;
            continue;
        }
        let out = capture(
            &mut cmd,
            deadline.saturating_duration_since(Instant::now()),
            None,
            MAX_OUTPUT.saturating_sub(all.len()),
        )
        .map_err(|error| error.to_string())?;
        let stdout = out.stdout;
        if !out.status.success() {
            let msg = out
                .stderr
                .lines()
                .chain(stdout.lines())
                .map(str::trim)
                .find(|l| !l.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("exit code {}", out.status.code().unwrap_or(-1)));
            return Err(msg);
        }
        if stdout.len() > MAX_OUTPUT.saturating_sub(all.len()) {
            return Err(
                crate::platform::process::RunError::OutputLimit { limit: MAX_OUTPUT }.to_string(),
            );
        }
        all.push_str(&stdout);
    }
    Ok(all)
}

/// Writes the bundled samples into the plugins folder; returns their ids.
fn install_samples() -> std::io::Result<Vec<String>> {
    let root = plugins_dir().ok_or_else(|| std::io::Error::other("no settings folder"))?;
    let mut ids = Vec::new();
    for (id, file, bytes) in SAMPLES {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(file), bytes)?;
        if !ids.iter().any(|i| i == id) {
            ids.push((*id).to_owned());
        }
    }
    Ok(ids)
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

    #[test]
    fn samples_are_valid() {
        let dirs: std::collections::BTreeSet<&str> = SAMPLES.iter().map(|s| s.0).collect();
        for d in dirs {
            let toml = SAMPLES
                .iter()
                .find(|s| s.0 == d && s.1 == "plugin.toml")
                .unwrap();
            let m = mp::Manifest::parse(std::str::from_utf8(toml.2).unwrap()).unwrap();
            assert_eq!(m.id, d);
        }
    }
}
