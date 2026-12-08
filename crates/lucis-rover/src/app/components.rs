use super::App;
use crate::tools::Action;

impl App {
    fn component_action_allowed(&self) -> Result<(), String> {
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
        Ok(())
    }

    pub(crate) fn component_action(&mut self, action: Action) {
        let result = if action.mutates() {
            self.component_action_allowed()
                .and_then(|()| self.components.action(action))
        } else {
            self.components.action(action)
        };
        if let Err(error) = result {
            self.notify(error);
        }
    }

    pub(crate) fn poll_components(&mut self) -> Vec<String> {
        let mut update = self.components.poll();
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
