//! Settings controller.

use super::state::UpdateAction;
use crate::app::App;

impl App {
    pub(in crate::features::settings) fn update_page_action(&mut self, a: UpdateAction) {
        let source = crate::update::Source::from_settings(&self.settings);
        let installed = crate::update::layout().is_some();
        match a {
            UpdateAction::Check => self.updater.check(source, false, false),
            UpdateAction::Install => self.updater.check(source, true, false),
            UpdateAction::Everything => {
                self.updater.check(source, installed, false);
                self.component_action(crate::tools::Action::UpdateAll);
            }
            UpdateAction::Restart => self.restart_app(),
            UpdateAction::Switch(v, restore) => match crate::update::switch_to(&v, restore) {
                Ok(()) => self.restart_app(),
                Err(e) => self.notify(e),
            },
        }
    }
}
