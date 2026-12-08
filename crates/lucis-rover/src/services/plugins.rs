//! Immutable enabled plugin snapshots, preview dispatch and column workers.

use crate::session::Session;
use lucis_rover_core::entry::Entry;
use lucis_rover_plugins as mp;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

mod columns;
mod samples;
pub(crate) use columns::ColumnCache;
pub(crate) use samples::{InstallFailure, InstallReport, install_samples_in};

/// An enabled set owned by a feature and captured by its background requests.
#[derive(Clone, Debug, Default)]
pub(crate) struct Snapshot(Arc<Vec<mp::Plugin>>);

impl Snapshot {
    pub(crate) fn new(plugins: Vec<mp::Plugin>) -> Self {
        Self(Arc::new(plugins))
    }

    /// Empty sets are equivalent; nonempty sets retain their publication identity.
    pub(crate) fn same_revision(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || (self.is_empty() && other.is_empty())
    }
}

impl std::ops::Deref for Snapshot {
    type Target = [mp::Plugin];

    fn deref(&self) -> &Self::Target {
        self.0.as_slice()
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
pub(crate) fn preview_for(
    plugins: &Snapshot,
    path: &Path,
) -> Option<(String, Result<mp::PreviewOut, String>)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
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
    pub(super) plugins: Snapshot,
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
pub(crate) fn all_columns(plugins: &Snapshot, hidden: &[String]) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for p in plugins.iter() {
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
    plugins: &Snapshot,
    hidden: &[String],
    entries: &mut dyn Iterator<Item = &Entry>,
) -> Vec<ColRef> {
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

/// Adds missing bundled samples without changing or enabling existing plugin entries.
pub(crate) fn install_samples() -> Result<InstallReport, InstallFailure> {
    let root = plugins_dir().ok_or_else(|| InstallFailure {
        report: InstallReport::default(),
        message: "No settings folder is available.".into(),
    })?;
    install_samples_in(&root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::atomic::{AtomicU64, Ordering},
        time::{SystemTime, UNIX_EPOCH},
    };

    struct Temp(PathBuf);

    impl Temp {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "lucis-sample-install-{}-{stamp}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            if let Err(error) = std::fs::remove_dir_all(&self.0) {
                eprintln!(
                    "Owned plugin installation fixture cleanup failed at {}: {error}",
                    self.0.display()
                );
            }
        }
    }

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

    #[test]
    fn sample_installation_preserves_custom_plugin_folders_without_enabling_them() {
        let temp = Temp::new();
        let root = temp.0.join("plugins");
        let custom = root.join("copy-sha256");
        std::fs::create_dir_all(&custom).unwrap();
        std::fs::write(custom.join("hash.ps1"), b"owned customized script").unwrap();
        let report = install_samples_in(&root).unwrap();
        assert_eq!(
            std::fs::read(custom.join("hash.ps1")).unwrap(),
            b"owned customized script"
        );
        assert!(!custom.join("plugin.toml").exists());
        assert!(!report.installed.iter().any(|id| id == "copy-sha256"));
        assert_eq!(report.preserved, ["copy-sha256"]);
        assert_eq!(report.installed.len(), 4);
    }

    #[test]
    fn sample_installation_preserves_junction_targets_without_writing_through_them() {
        let temp = Temp::new();
        let root = temp.0.join("plugins");
        let target = temp.0.join("other-data");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("hash.ps1"), b"owned junction-target script").unwrap();
        let junction = root.join("copy-sha256");
        let identity =
            lucis_rover_platform::fs::links::create_junction(&target, &junction).unwrap();
        let report = install_samples_in(&root).unwrap();
        assert_eq!(
            std::fs::read(target.join("hash.ps1")).unwrap(),
            b"owned junction-target script"
        );
        assert!(!target.join("plugin.toml").exists());
        assert!(!report.installed.iter().any(|id| id == "copy-sha256"));
        assert_eq!(report.preserved, ["copy-sha256"]);
        lucis_rover_platform::fs::links::remove_link(&junction, identity).unwrap();
    }

    #[test]
    fn sample_installation_preserves_non_directory_collisions_and_installs_other_samples() {
        let temp = Temp::new();
        let root = temp.0.join("plugins");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("hex-view"), b"owned existing file").unwrap();
        let report = install_samples_in(&root).unwrap();
        assert_eq!(
            std::fs::read(root.join("hex-view")).unwrap(),
            b"owned existing file"
        );
        assert!(!report.installed.iter().any(|id| id == "hex-view"));
        assert_eq!(report.preserved, ["hex-view"]);
        assert_eq!(report.installed.len(), 4);
    }

    #[test]
    fn sample_installation_retains_completed_packages_and_cleans_an_owned_partial_write() {
        use std::io::Write;
        let temp = Temp::new();
        let root = temp.0.join("plugins");
        let failure = samples::install_using(&root, |path, file, bytes| {
            if path.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new("hex-view")) {
                file.write_all(&bytes[..1])?;
                return Err(std::io::Error::other("injected sample write failure"));
            }
            file.write_all(bytes)
        })
        .unwrap_err();
        assert_eq!(failure.report.installed, ["image-size"]);
        assert!(
            failure
                .to_string()
                .contains("injected sample write failure")
        );
        assert!(!root.join("hex-view").exists());
        assert!(!root.join("open-in-vscode").exists());
        for (_, name, bytes) in SAMPLES.iter().filter(|sample| sample.0 == "image-size") {
            assert_eq!(
                std::fs::read(root.join("image-size").join(name)).unwrap(),
                *bytes
            );
        }
    }

    #[test]
    fn sample_installation_preserves_foreign_file_replacements_during_owned_cleanup() {
        use std::io::Write;
        let temp = Temp::new();
        let root = temp.0.join("plugins");
        let package = root.join("image-size");
        let moved = temp.0.join("moved-output");
        let failure = samples::install_using(&root, |path, file, bytes| {
            file.write_all(bytes)?;
            if path.file_name() == Some(std::ffi::OsStr::new("plugin.toml")) {
                std::fs::rename(path, &moved)?;
                std::fs::write(path, b"owned replacement manifest")?;
            }
            Ok(())
        })
        .unwrap_err();
        assert!(failure.report.installed.is_empty());
        assert!(
            failure.to_string().contains("moved or replaced"),
            "{failure}"
        );
        assert_eq!(
            std::fs::read(package.join("plugin.toml")).unwrap(),
            b"owned replacement manifest"
        );
        assert!(!package.join("image_size.wasm").exists());
        assert!(
            failure
                .to_string()
                .contains("Couldn't clean up owned sample output")
        );
        assert!(!moved.exists());
    }

    #[test]
    fn sample_installation_cleans_creator_owned_partial_files_during_unwinding() {
        use std::io::Write;
        let temp = Temp::new();
        let root = temp.0.join("plugins");
        let result = std::panic::catch_unwind(|| {
            samples::install_using(&root, |_, file, bytes| {
                file.write_all(&bytes[..1]).unwrap();
                panic!("injected sample writer panic");
            })
        });
        assert!(result.is_err());
        assert!(std::fs::read_dir(&root).unwrap().next().is_none());
    }
}
