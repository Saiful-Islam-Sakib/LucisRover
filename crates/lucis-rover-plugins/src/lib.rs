//! Plugins: script actions (context menu, palette, toolbar, shortcuts) and sandboxed
//! WebAssembly previews and list columns. See `docs/PLUGINS.md`.

pub mod action;
pub mod manifest;
pub mod wasm;

use std::io::Read;
use std::path::{Path, PathBuf};

pub use action::{Item, Run, applies, plan};
pub use manifest::{Action, Align, Column, Manifest, Mode, Output, Place, Preview, Targets};
pub use wasm::{PreviewOut, WasmModule};

/// A plugin folder that was found, loaded or not.
#[derive(Debug, Clone)]
pub struct Plugin {
    pub dir: PathBuf,
    pub manifest: Option<Manifest>,
    pub wasm: Option<WasmModule>,
    /// Why the plugin can't be used (bad manifest or module).
    pub error: Option<String>,
}

impl Plugin {
    /// The plugin's id, or the folder name if the manifest didn't load.
    pub fn id(&self) -> String {
        match &self.manifest {
            Some(m) => m.id.clone(),
            None => self
                .dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        }
    }

    pub fn load(dir: &Path) -> Self {
        let mut p = Plugin {
            dir: dir.to_path_buf(),
            manifest: None,
            wasm: None,
            error: None,
        };
        let text = match std::fs::read_to_string(dir.join("plugin.toml")) {
            Ok(t) => t,
            Err(e) => {
                p.error = Some(format!("can't read plugin.toml: {e}"));
                return p;
            }
        };
        let m = match Manifest::parse(&text) {
            Ok(m) => m,
            Err(e) => {
                p.error = Some(format!("plugin.toml: {e}"));
                return p;
            }
        };
        if let Some(file) = &m.wasm {
            match std::fs::read(dir.join(file))
                .map_err(|e| format!("can't read {file}: {e}"))
                .and_then(|b| WasmModule::new(&b).map_err(|e| format!("{file}: {e}")))
            {
                Ok(w) => {
                    let missing = [
                        ("preview", !m.previews.is_empty()),
                        ("column", !m.columns.is_empty()),
                    ]
                    .into_iter()
                    .find(|(f, used)| *used && !w.exports(f));
                    match missing {
                        Some((f, _)) => p.error = Some(format!("{file} doesn't export `{f}`")),
                        None => p.wasm = Some(w),
                    }
                }
                Err(e) => p.error = Some(e),
            }
        }
        p.manifest = Some(m);
        p
    }

    /// The manifest, if the plugin is usable.
    pub fn ok(&self) -> Option<&Manifest> {
        if self.error.is_some() {
            None
        } else {
            self.manifest.as_ref()
        }
    }
}

/// Loads every `<root>/<folder>/plugin.toml`, sorted by name. Duplicate ids are marked broken.
pub fn scan(root: &Path) -> Vec<Plugin> {
    let Ok(rd) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|d| d.join("plugin.toml").is_file())
        .collect();
    dirs.sort();
    let mut out: Vec<Plugin> = dirs.iter().map(|d| Plugin::load(d)).collect();
    let mut seen = std::collections::HashSet::new();
    for p in &mut out {
        if p.manifest.is_some() && !seen.insert(p.id()) {
            p.error = Some(format!("another plugin already uses the id {:?}", p.id()));
        }
    }
    out.sort_by_key(|p| {
        p.manifest
            .as_ref()
            .map(|m| m.name.to_lowercase())
            .unwrap_or_else(|| p.id())
    });
    out
}

/// Reads at most `max` bytes from the start of `path`.
pub fn read_prefix(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    read_prefix_from(std::fs::File::open(path)?, max)
}

/// Reads at most `max` bytes from an already-open input.
pub fn read_prefix_from(reader: impl Read, max: u64) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    reader.take(max).read_to_end(&mut buf)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_and_reports_errors() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("lucis-plugins-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        for (dir, toml) in [
            (
                "good",
                "id = \"good\"\nname = \"Good\"\n[[action]]\nid=\"a\"\ntitle=\"A\"\nrun=\"x\"",
            ),
            ("bad", "id = \"BAD\"\nname = \"Bad\""),
            ("zdupe", "id = \"good\"\nname = \"Zed\""),
            (
                "nowasm",
                "id = \"nw\"\nname = \"No wasm\"\nwasm = \"m.wasm\"",
            ),
        ] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("plugin.toml"), toml).unwrap();
        }
        std::fs::create_dir_all(root.join("empty")).unwrap();
        let found = scan(&root);
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(found.len(), 4);
        let by = |n: &str| found.iter().find(|p| p.dir.ends_with(n)).unwrap();
        assert!(by("good").ok().is_some());
        assert!(by("bad").error.is_some());
        assert!(by("zdupe").error.as_deref().unwrap().contains("already"));
        assert!(by("nowasm").error.as_deref().unwrap().contains("m.wasm"));
    }

    #[test]
    fn sample_plugins_load_and_run() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/samples");
        let found = scan(&root);
        assert_eq!(found.len(), 5);
        for p in &found {
            assert!(p.error.is_none(), "{}: {:?}", p.id(), p.error);
        }
        let get = |id: &str| found.iter().find(|p| p.id() == id).unwrap();
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        let img = get("image-size").wasm.as_ref().unwrap();
        assert_eq!(img.column("dims", "a.png", &png).unwrap(), "640 × 480");
        assert_eq!(img.column("dims", "a.png", b"nope").unwrap(), "");
        let hex = get("hex-view").wasm.as_ref().unwrap();
        let p = hex.preview("x.bin", b"MZ hello").unwrap();
        assert!(p.mono);
        assert!(p.text.starts_with("00000000  4D 5A"), "{}", p.text);
        assert_eq!(p.table[0], ("Bytes shown".to_owned(), "8".to_owned()));
    }
}
