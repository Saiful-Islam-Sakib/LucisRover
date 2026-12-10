//! Settings controller.

use super::{
    state::UpdateAction,
    view::{self, ShortcutEdit},
};
use crate::app::App;

impl App {
    pub(in crate::features::settings) fn update_page_action(&mut self, a: UpdateAction) {
        let source = crate::update::Source::from_settings(&self.preferences.settings);
        let installed = crate::update::layout().is_some();
        let result = match a {
            UpdateAction::Check => self.services.updater.check(source, false, false),
            UpdateAction::Install => self.services.updater.check(source, true, false),
            UpdateAction::Everything => {
                let result = self.services.updater.check(source, installed, false);
                if self.services.updater.state.restore_issue.is_none() {
                    self.component_action(crate::tools::Action::UpdateAll);
                }
                result
            }
            UpdateAction::Restart => {
                self.restart_app();
                return;
            }
            UpdateAction::Switch(version, restore) => {
                self.services.updater.switch(version, restore)
            }
            UpdateAction::ResolveRestore(retry) => self.services.updater.resolve_restore(retry),
        };
        if let Err(error) = result {
            self.notify(error);
        }
    }
}

impl App {
    pub(crate) fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.presentation.settings_open {
            self.presentation.shortcut_edit = ShortcutEdit::default();
            self.services.components.request_everything_status(false);
            return;
        }

        let content = self.services.content.shared().cloned();
        let env = view::Env {
            plugins: &self.features.plugins,
            components: &self.services.components.state,
            everything: &self.services.components.everything_status,
            updater: &self.services.updater,
            content: content.as_deref(),
            backdrop_active: self.backdrop_active(),
        };
        let outcome = view::show(
            ctx,
            &mut self.preferences.settings,
            &mut self.presentation.shortcut_edit,
            env,
        );
        self.presentation.settings_open = outcome.open;
        if outcome.rebuild_content {
            self.services.content.rebuild();
        }
        if let Some(a) = outcome.plugin {
            self.plugin_page_action(a);
        }
        if let Some(a) = outcome.update {
            self.update_page_action(a);
        }
        if let Some(action) = outcome.component {
            self.component_action(action);
        }
        self.services.components.request_everything_status(
            outcome.check_everything
                && self.presentation.settings_open
                && self.preferences.settings.everything_ipc,
        );
        if self.preferences.settings != outcome.before {
            self.apply_settings(ctx);
            // A new default view applies to tabs that don't have a remembered view yet.
            if self.preferences.settings.default_view != outcome.before.default_view {
                for side in &mut self.navigation.sides {
                    for tab in side.tabs.iter_mut() {
                        tab.view = self.preferences.settings.default_view;
                    }
                }
            }
        }
    }
}
