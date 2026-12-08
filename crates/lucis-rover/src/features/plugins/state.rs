//! Feature state and non-rendering logic.

use crate::services::plugins::{ColumnCache, Snapshot};
use lucis_rover_plugins as mp;
use std::path::PathBuf;

/// What the Settings page asked for.
pub(crate) enum PageAction {
    OpenFolder,
    Reload,
    InstallSamples,
}

pub(super) struct Confirm {
    pub(super) text: String,
    pub(super) action: mp::Action,
    pub(super) plugin_dir: PathBuf,
    pub(super) items: Vec<mp::Item>,
    pub(super) dir: PathBuf,
}

#[derive(Default)]
pub(crate) struct PluginState {
    /// Every plugin folder found, usable or not.
    pub all: Vec<mp::Plugin>,
    pub(crate) active: Snapshot,
    enabled: Option<Vec<String>>,
    scan_error: Option<String>,
    pub columns: ColumnCache,
    pub(super) actions: super::actions::Actions,
    pub(super) discovery: super::discovery::Discovery,
    pub(super) management: super::management::Management,
    pub(super) confirm: Option<Confirm>,
}

impl PluginState {
    #[cfg(test)]
    fn scan_in(&mut self, dir: &std::path::Path) {
        self.accept_scan(mp::scan(dir));
    }

    pub(super) fn accept_scan(&mut self, result: Result<mp::ScanReport, String>) {
        let report = match result {
            Ok(report) => report,
            Err(error) => {
                self.scan_error = Some(format!("{error}\nThe previous plugin catalog was kept."));
                return;
            }
        };
        if let Some(error) = report.diagnostic_text() {
            if report.cancelled || !self.all.is_empty() {
                self.scan_error = Some(format!(
                    "Plugin discovery was incomplete:\n{error}\nThe previous plugin catalog was kept."
                ));
                return;
            }
            self.scan_error = Some(format!("Plugin discovery was incomplete:\n{error}"));
        } else {
            self.scan_error = None;
        }
        self.all = report.plugins;
        self.enabled = None;
    }

    pub(crate) fn discovery_error(&self) -> Option<String> {
        let messages: Vec<_> = self
            .scan_error
            .iter()
            .map(String::as_str)
            .chain(self.discovery.error())
            .collect();
        (!messages.is_empty()).then(|| messages.join("\n"))
    }

    pub(super) fn scan_notice(&self) -> String {
        if let Some(error) = self.discovery_error() {
            return error;
        }
        let bad = self
            .all
            .iter()
            .filter(|plugin| plugin.error.is_some())
            .count();
        match (self.all.len(), bad) {
            (0, _) => "No plugins found.".into(),
            (count, 0) => format!("Found {count} plugins."),
            (count, bad) => format!("Found {count} plugins; {bad} can't be loaded."),
        }
    }

    pub(super) fn sync(&mut self, enabled: &[String]) {
        if self.enabled.as_deref() == Some(enabled) {
            return;
        }
        self.enabled = Some(enabled.to_vec());
        let active = self
            .all
            .iter()
            .filter(|plugin| plugin.ok().is_some() && enabled.contains(&plugin.id()))
            .cloned()
            .collect();
        self.active = Snapshot::new(active);
        self.columns.clear();
    }

    pub(crate) fn modal_open(&self) -> bool {
        self.confirm.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::plugins::view::{menu_items, shortcuts};

    fn state(id: &str) -> PluginState {
        let manifest = mp::Manifest::parse(&format!(
            "id = '{id}'\nname = '{id}'\n[[action]]\nid = 'open'\ntitle = 'Open'\nrun = 'unused'\nshortcut = 'Ctrl+Alt+V'"
        )).unwrap();
        let mut state = PluginState {
            all: vec![mp::Plugin {
                dir: PathBuf::from(id),
                manifest: Some(manifest),
                wasm: None,
                error: None,
            }],
            ..Default::default()
        };
        state.sync(&[id.into()]);
        state
    }

    fn menu_ids(snapshot: &Snapshot) -> Vec<String> {
        menu_items(snapshot, mp::Place::Palette, None)
            .into_iter()
            .map(|item| item.r.plugin)
            .collect()
    }

    #[test]
    fn independent_owners_and_captured_requests_keep_their_own_enabled_set() {
        let mut first = state("first");
        let captured = first.active.clone();
        let second = state("second");
        assert_eq!(menu_ids(&first.active), ["first"]);
        assert_eq!(menu_ids(&second.active), ["second"]);
        assert_eq!(shortcuts(&captured)[0].0.plugin, "first");
        assert_eq!(shortcuts(&second.active)[0].0.plugin, "second");

        first.sync(&[]);
        assert!(menu_ids(&first.active).is_empty());
        assert!(shortcuts(&first.active).is_empty());
        assert_eq!(menu_ids(&captured), ["first"]);
        assert_eq!(menu_ids(&second.active), ["second"]);
    }

    #[test]
    fn a_failed_catalog_refresh_does_not_silently_disable_the_previous_plugins() {
        let mut state = state("retained");
        let invalid_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        assert!(invalid_root.is_file());
        state.scan_in(&invalid_root);
        state.sync(&["retained".into()]);
        assert_eq!(
            menu_ids(&state.active),
            ["retained"],
            "A discovery failure must retain the previous usable catalog"
        );
        assert!(
            state
                .discovery_error()
                .is_some_and(|error| error.contains("previous"))
        );
    }

    #[test]
    fn partial_refresh_retains_an_existing_catalog_and_success_clears_the_diagnostic() {
        let replacement = state("replacement").all;
        let partial = || mp::ScanReport {
            plugins: replacement.clone(),
            diagnostics: vec!["injected folder entry error".into()],
            ..Default::default()
        };
        let mut existing = state("retained");
        existing.accept_scan(Ok(partial()));
        existing.sync(&["retained".into()]);
        assert_eq!(menu_ids(&existing.active), ["retained"]);
        assert!(
            existing
                .scan_notice()
                .contains("injected folder entry error")
        );

        let mut initial = PluginState::default();
        initial.accept_scan(Ok(partial()));
        initial.sync(&["replacement".into()]);
        assert_eq!(menu_ids(&initial.active), ["replacement"]);
        assert!(initial.discovery_error().is_some());

        existing.accept_scan(Ok(mp::ScanReport {
            plugins: replacement,
            ..Default::default()
        }));
        existing.sync(&["replacement".into()]);
        assert_eq!(menu_ids(&existing.active), ["replacement"]);
        assert!(existing.discovery_error().is_none());
    }
}
