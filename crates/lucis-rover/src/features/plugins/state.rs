//! Feature state and non-rendering logic.

use crate::services::plugins::{self, ColumnCache, Snapshot};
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
    pub columns: ColumnCache,
    pub(super) actions: super::actions::Actions,
    pub(super) confirm: Option<Confirm>,
}

impl PluginState {
    pub(super) fn scan(&mut self) {
        self.all = plugins::plugins_dir()
            .map(|dir| mp::scan(&dir))
            .unwrap_or_default();
        self.enabled = None;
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
}
