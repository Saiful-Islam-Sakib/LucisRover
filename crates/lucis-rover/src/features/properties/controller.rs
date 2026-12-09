use super::edits::Change;
use crate::app::App;
use std::path::PathBuf;

impl App {
    /// Opens our Properties window for the selection or current folder.
    pub(crate) fn open_properties(&mut self, paths: Vec<PathBuf>) {
        if let Err(error) = self
            .features
            .props
            .open(paths, &crate::ui::repaint::wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(super) fn change_properties(&mut self, change: Change) {
        let result = if let Some(reason) = self.features.ops.mutation_block_reason() {
            Err(reason.into())
        } else if self.features.ops.busy()
            || self.file_diff_saving()
            || self.features.storage.changing_storage()
            || self.features.network.connections_running()
            || self.features.plugins.actions_running()
            || self.services.components.installing()
            || self.features.cloud.configuration_running()
        {
            Err(
                "Wait for current file operations, saves, storage/network/cloud requests, plugin actions and component installations to finish before changing Properties."
                    .into(),
            )
        } else {
            self.features
                .props
                .submit(change, &crate::ui::repaint::wake(&self.ctx))
        };
        if let Err(error) = result {
            if let Some(window) = &mut self.features.props.window {
                window.message = Some(error.clone());
            }
            self.notify(error);
        }
    }

    pub(crate) fn poll_properties(&mut self) -> Vec<String> {
        let mut notices = self.features.props.poll();
        let wake = crate::ui::repaint::wake(&self.ctx);
        if let Some(completion) = self.features.props.poll_edit(&wake) {
            self.folder_sizes_changed(&completion.changes);
            self.refresh_changed_panes(&completion.changes, &[]);
            if completion.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
                self.cancel_quit();
                notices.push(format!(
                    "Closing paused because the Properties change for {} failed. Review its details before closing.",
                    completion.path.display()
                ));
            }
            if let Some(notice) = completion.notice {
                notices.push(notice);
            }
            self.finish_quit();
        }
        notices
    }
}
