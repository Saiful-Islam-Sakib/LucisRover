//! Enabled plugin registry, preview dispatch and column workers.

use crate::session::Session;
use lucis_rover_core::entry::Entry;
use lucis_rover_plugins as mp;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, OnceLock, RwLock},
};

mod columns;
pub(crate) use columns::ColumnCache;

/// Enabled, working plugins; read from preview threads too.
fn active_lock() -> &'static RwLock<Arc<Vec<mp::Plugin>>> {
    static ACTIVE: OnceLock<RwLock<Arc<Vec<mp::Plugin>>>> = OnceLock::new();
    ACTIVE.get_or_init(Default::default)
}

pub(crate) fn active() -> Arc<Vec<mp::Plugin>> {
    active_lock().read().map(|a| a.clone()).unwrap_or_default()
}

pub(crate) fn publish(plugins: Vec<mp::Plugin>) {
    if let Ok(mut active) = active_lock().write() {
        *active = Arc::new(plugins);
    }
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
        let result = read_prefix(path, pv.bytes())
            .map_err(|e| format!("Couldn't read the file: {e}"))
            .and_then(|data| w.preview(&name, &data));
        return Some((m.name.clone(), result));
    }
    None
}

fn read_prefix(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    mp::read_prefix_from(lucis_rover_ops::osfs::open_snapshot(path)?, max)
}

// ---- columns ---------------------------------------------------------------------------

/// A plugin column shown in Details view.
#[derive(Clone)]
pub(crate) struct ColRef {
    pub(super) plugins: Arc<Vec<mp::Plugin>>,
    pub(super) p: usize,
    pub(super) c: usize,
    pub key: String,
    pub title: String,
    pub width: f32,
    pub right: bool,
}

impl ColRef {
    pub(super) fn column(&self) -> Option<&mp::Column> {
        self.plugins.get(self.p)?.ok()?.columns.get(self.c)
    }

    pub(crate) fn wants(&self, e: &Entry) -> bool {
        !e.is_dir
            && self.column().is_some_and(|column| {
                mp::manifest::ext_matches(&column.extensions, &e.display_name)
            })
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

pub(super) const SAMPLES: &[(&str, &str, &[u8])] = &[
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

/// Runs each process in turn; output is captured unless the action shows a window.
pub(crate) fn execute(runs: &[mp::Run], window: bool) -> Result<String, String> {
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
pub(crate) fn install_samples() -> std::io::Result<Vec<String>> {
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
    fn samples_are_valid() {
        let dirs: std::collections::BTreeSet<&str> =
            SAMPLES.iter().map(|sample| sample.0).collect();
        for dir in dirs {
            let toml = SAMPLES
                .iter()
                .find(|sample| sample.0 == dir && sample.1 == "plugin.toml")
                .unwrap();
            let manifest = mp::Manifest::parse(std::str::from_utf8(toml.2).unwrap()).unwrap();
            assert_eq!(manifest.id, dir);
        }
    }
}
