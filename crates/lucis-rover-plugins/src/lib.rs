//! Plugins: script actions (context menu, palette, toolbar, shortcuts) and sandboxed
//! WebAssembly previews and list columns. See `docs/PLUGINS.md`.

#![forbid(unsafe_code)]

pub mod action;
mod discovery;
mod load;
pub mod manifest;
pub mod wasm;

use std::io::Read;
use std::path::{Path, PathBuf};

pub use action::{Item, Run, applies, plan};
pub use discovery::{ScanReport, scan, scan_cancellable};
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

    /// The manifest, if the plugin is usable.
    pub fn ok(&self) -> Option<&Manifest> {
        if self.error.is_some() {
            None
        } else {
            self.manifest.as_ref()
        }
    }
}

fn short(message: String) -> String {
    let mut text: String = message.chars().take(1024).collect();
    if text.len() < message.len() {
        text.push_str("... (message truncated)");
    }
    text
}

/// Reads at most `max` bytes from the start of `path`.
pub fn read_prefix(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    read_prefix_from(lucis_rover_platform::fs::open_snapshot(path)?, max)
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

    pub(super) struct Temp(pub(super) PathBuf);

    impl Temp {
        pub(super) fn new() -> Self {
            let stamp = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "lucis-plugin-limits-{}-{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                eprintln!("Owned plugin limit fixture cleanup failed: {error}");
            }
        }
    }

    #[test]
    fn refuses_oversized_valid_manifests_before_parsing_them() {
        let temp = Temp::new();
        let mut text = b"id = 'large'\nname = 'Large'\n".to_vec();
        text.resize(1024 * 1024 + 1, b' ');
        std::fs::write(temp.0.join("plugin.toml"), text).unwrap();
        let plugin = Plugin::load(&temp.0);
        assert!(
            plugin
                .error
                .as_deref()
                .is_some_and(|error| error.contains("limit")),
            "Oversized plugin input must be rejected explicitly"
        );
    }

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
        let report = scan(&root).unwrap();
        assert!(report.complete());
        let found = report.plugins;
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
        let report = scan(&root).unwrap();
        assert!(report.complete());
        let found = report.plugins;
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
