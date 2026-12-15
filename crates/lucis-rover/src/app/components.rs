use super::{App, Mutation};
use crate::tools::Action;

impl App {
    fn prepare_component_action(&self, action: Action) -> Result<(), String> {
        if let Some(reason) = self.mutation_reason(Mutation::Components) {
            return Err(reason.into());
        }
        let changes_cloud_tools = match action {
            Action::Install(comp) => crate::tools::Comp::CLOUD.contains(&comp),
            Action::InstallMissing(comps) => comps
                .iter()
                .any(|comp| crate::tools::Comp::CLOUD.contains(comp)),
            Action::UpdateAll => true,
            _ => false,
        };
        if changes_cloud_tools {
            self.features.cloud.svc.pause_configuration()?;
        }
        Ok(())
    }

    pub(crate) fn try_component_action(&mut self, action: Action) -> Result<(), String> {
        if action.mutates() {
            self.prepare_component_action(action)?;
        }
        let result = self.services.components.action(action);
        if result.is_err() && action.mutates() && !self.services.components.installing() {
            self.features.cloud.resume_cloud_connections_if_ready();
        }
        result
    }

    pub(crate) fn component_action(&mut self, action: Action) {
        let result = self.try_component_action(action);
        if let Err(error) = result {
            self.notify(error);
        }
    }

    pub(crate) fn poll_components(&mut self) -> Vec<String> {
        if !self.presentation.settings_open || !self.preferences.settings.everything_ipc {
            self.services.components.request_everything_status(false);
        }
        let mut update = self.services.components.poll();
        if update.installation_completed {
            if let Err(error) = self.features.cloud.refresh_tools() {
                update.notices.push(error);
            }
            self.features.cloud.resume_cloud_connections_if_ready();
        }
        if update.long_paths_changed
            && self.preferences.settings.warn_long_paths
            && !self.preferences.settings.long_paths_offered
            && matches!(self.services.components.state.long_paths, Some(Ok(false)))
        {
            self.preferences.settings.long_paths_offered = true;
            update.notices.push(
                "Windows' system-wide long-path support is off, so external programs may fail on paths over 260 characters. Review Settings › Components to change that Windows setting.".to_owned(),
            );
        }
        if update.failed_installation
            && (self.features.ops.quitting || self.features.ops.confirm_quit)
        {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a component request failed. Inspect its outcome and recheck before retrying or closing.".into(),
            );
        }
        update.notices
    }
}
