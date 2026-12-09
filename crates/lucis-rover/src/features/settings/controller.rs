//! Settings controller.

use super::state::UpdateAction;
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
                self.component_action(crate::tools::Action::UpdateAll);
                result
            }
            UpdateAction::Restart => {
                self.restart_app();
                return;
            }
            UpdateAction::Switch(version, restore) => {
                self.services.updater.switch(version, restore)
            }
        };
        if let Err(error) = result {
            self.notify(error);
        }
    }
}
