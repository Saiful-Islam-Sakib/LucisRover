//! Feature state and non-rendering logic.

use crate::services::plugins::{self, ColumnCache};
use lucis_rover_plugins as mp;
use std::path::PathBuf;

/// What the Settings page asked for.
pub(crate) enum PageAction {
    OpenFolder,
    Reload,
    InstallSamples,
}

// ---- state and running actions ---------------------------------------------------------

pub(crate) struct PluginDone {
    pub(super) title: String,
    pub(super) result: Result<String, String>,
    pub(super) output: mp::Output,
    pub(super) refresh: Option<PathBuf>,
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
    enabled: Option<Vec<String>>,
    pub columns: ColumnCache,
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
        plugins::publish(active);
        self.columns.clear();
    }

    pub(crate) fn modal_open(&self) -> bool {
        self.confirm.is_some()
    }
}
