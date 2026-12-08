use crate::{Plugin, load::Loader, short};
use lucis_rover_platform::fs::os_path;
use std::{
    collections::HashSet,
    ffi::OsString,
    fs::{self, DirEntry},
    io,
    path::Path,
};

const MAX_ENTRIES: usize = 20_000;
const MAX_PLUGINS: usize = 1024;
const MAX_DIAGNOSTICS: usize = 8;

#[derive(Debug, Default)]
pub struct ScanReport {
    pub plugins: Vec<Plugin>,
    pub diagnostics: Vec<String>,
    pub omitted_diagnostics: usize,
    pub cancelled: bool,
}

impl ScanReport {
    pub fn complete(&self) -> bool {
        !self.cancelled && self.diagnostics.is_empty() && self.omitted_diagnostics == 0
    }

    pub fn diagnostic_text(&self) -> Option<String> {
        let mut messages = self.diagnostics.clone();
        if self.omitted_diagnostics != 0 {
            messages.push(format!(
                "{} additional plugin discovery problem(s) were omitted.",
                self.omitted_diagnostics
            ));
        }
        if self.cancelled {
            messages.push("Plugin discovery was cancelled.".into());
        }
        (!messages.is_empty()).then(|| messages.join("\n"))
    }

    fn problem(&mut self, message: String) {
        if self.diagnostics.len() < MAX_DIAGNOSTICS {
            self.diagnostics.push(short(message));
        } else {
            self.omitted_diagnostics += 1;
        }
    }
}

/// Loads bounded plugin inputs, retaining partial discovery diagnostics and per-plugin errors.
pub fn scan(root: &Path) -> Result<ScanReport, String> {
    scan_cancellable(root, || false)
}

/// Cancellation is checked between I/O/parse/compilation stages, not inside native calls.
pub fn scan_cancellable(root: &Path, cancelled: impl Fn() -> bool) -> Result<ScanReport, String> {
    if cancelled() {
        return Ok(ScanReport {
            cancelled: true,
            ..Default::default()
        });
    }
    let entries = match fs::read_dir(os_path(root)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(ScanReport::default()),
        Err(error) => {
            return Err(short(format!(
                "Couldn't read the plugins folder: {error}\n{}",
                root.display()
            )));
        }
    };
    Ok(scan_entries(root, entries, &cancelled))
}

fn scan_entries(
    root: &Path,
    entries: impl Iterator<Item = io::Result<DirEntry>>,
    cancelled: &impl Fn() -> bool,
) -> ScanReport {
    let mut report = ScanReport::default();
    let mut dirs = Vec::<OsString>::new();
    for (count, entry) in entries.enumerate() {
        if cancelled() {
            report.cancelled = true;
            break;
        }
        if count == MAX_ENTRIES {
            report.problem(format!(
                "Plugin discovery reached the {MAX_ENTRIES}-entry limit."
            ));
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                report.problem(format!("Couldn't read a plugin folder entry: {error}"));
                continue;
            }
        };
        let name = entry.file_name();
        let dir = root.join(&name);
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => {}
            Ok(_) => continue,
            Err(error) => {
                report.problem(format!(
                    "Couldn't inspect a plugin folder: {error}\n{}",
                    dir.display()
                ));
                continue;
            }
        }
        match fs::metadata(os_path(&dir.join("plugin.toml"))) {
            Ok(metadata) if metadata.is_file() => dirs.push(name),
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => report.problem(format!(
                "Couldn't inspect a plugin manifest: {error}\n{}",
                dir.display()
            )),
        }
    }
    dirs.sort();
    if dirs.len() > MAX_PLUGINS {
        report.problem(format!(
            "Plugin discovery reached the {MAX_PLUGINS}-plugin limit."
        ));
        dirs.truncate(MAX_PLUGINS);
    }
    let mut loader = Loader::new(cancelled);
    for name in dirs {
        if cancelled() {
            report.cancelled = true;
            break;
        }
        report.plugins.push(loader.load(&root.join(name)));
    }
    if cancelled() {
        report.cancelled = true;
    }
    let mut seen = HashSet::new();
    for plugin in &mut report.plugins {
        if plugin.manifest.is_some() && !seen.insert(plugin.id()) {
            plugin.error = Some(short(format!(
                "another plugin already uses the id {:?}",
                plugin.id()
            )));
        }
    }
    report.plugins.sort_by_key(|plugin| {
        plugin
            .manifest
            .as_ref()
            .map(|manifest| manifest.name.to_lowercase())
            .unwrap_or_else(|| plugin.id())
    });
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::Temp;

    #[test]
    fn missing_roots_are_empty_but_invalid_roots_are_explicit_errors() {
        let temp = Temp::new();
        let missing = scan(&temp.0.join("missing")).unwrap();
        assert!(missing.complete() && missing.plugins.is_empty());
        let invalid = temp.0.join("not-a-folder");
        fs::write(&invalid, "owned sentinel").unwrap();
        assert!(scan(&invalid).unwrap_err().contains("plugins folder"));
        assert_eq!(fs::read(invalid).unwrap(), b"owned sentinel");
    }

    #[test]
    fn partial_enumeration_keeps_readable_plugins_with_bounded_diagnostics() {
        let temp = Temp::new();
        let dir = temp.0.join("good");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join("plugin.toml"), "id = 'good'\nname = 'Good'").unwrap();
        let errors = (0..32).map(|_| Err(io::Error::other("injected entry failure")));
        let entries = fs::read_dir(&temp.0).unwrap().chain(errors);
        let report = scan_entries(&temp.0, entries, &|| false);
        assert!(!report.complete());
        assert_eq!(report.plugins.len(), 1);
        assert_eq!(report.plugins[0].id(), "good");
        assert!(report.plugins[0].ok().is_some());
        assert!(report.diagnostics.len() <= MAX_DIAGNOSTICS);
        assert!(report.omitted_diagnostics > 0);
        let diagnostic = report.diagnostic_text().unwrap();
        assert!(diagnostic.contains("injected entry failure") && diagnostic.contains("omitted"));
    }

    #[test]
    fn cancellation_before_discovery_does_not_inspect_an_invalid_root() {
        let invalid = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let report = scan_cancellable(&invalid, || true).unwrap();
        assert!(report.cancelled && !report.complete() && report.plugins.is_empty());
    }
}
