use super::App;
use crate::tools::Action;

impl App {
    fn prepare_component_action(&self, action: Action) -> Result<(), String> {
        if self.components.installing() {
            return Err("Wait for the accepted component installation to finish.".into());
        }
        if let Some(reason) = self.ops.mutation_block_reason() {
            return Err(reason.into());
        }
        if self.ops.busy()
            || self.props.is_editing()
            || self.file_diff_saving()
            || self.storage.changing_storage()
            || self.network.connections_running()
            || self.archive.opening()
            || self.plugins.actions_running()
            || self.cloud.configuration_running()
        {
            return Err("Wait for file operations, Properties changes, saves, storage/network/cloud requests, archive opens and plugin actions before installing components.".into());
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
            self.cloud.svc.pause_configuration()?;
        }
        Ok(())
    }

    pub(crate) fn try_component_action(&mut self, action: Action) -> Result<(), String> {
        if action.mutates() {
            self.prepare_component_action(action)?;
        }
        let result = self.components.action(action);
        if result.is_err() && action.mutates() && !self.components.installing() {
            self.cloud.resume_cloud_connections_if_ready();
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
        if !self.settings_open || !self.settings.everything_ipc {
            self.components.request_everything_status(false);
        }
        let mut update = self.components.poll();
        if update.installation_completed {
            if let Err(error) = self.cloud.refresh_tools() {
                update.notices.push(error);
            }
            self.cloud.resume_cloud_connections_if_ready();
        }
        if update.long_paths_changed
            && !self.settings.long_paths_offered
            && matches!(self.components.state.long_paths, Some(Ok(false)))
        {
            self.settings.long_paths_offered = true;
            update.notices.push(
                "Windows' long-path support is off, so programs opened from here may fail on paths over 260 characters. Turn it on in Settings › Components.".to_owned(),
            );
        }
        if update.failed_installation && (self.ops.quitting || self.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a component request failed. Inspect its outcome and recheck before retrying or closing.".into(),
            );
        }
        update.notices
    }
}
