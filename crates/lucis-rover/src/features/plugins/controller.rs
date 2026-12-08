use super::actions::Intent;
use crate::{app::App, ui::repaint::wake};
use lucis_rover_plugins as mp;
use std::path::PathBuf;

impl App {
    pub(super) fn plugin_action_allowed(&self) -> Result<(), String> {
        if let Some(reason) = self.ops.mutation_block_reason() {
            return Err(reason.into());
        }
        if self.ops.busy()
            || self.props.is_editing()
            || self.file_diff_saving()
            || self.storage.changing_storage()
            || self.network.connections_running()
            || self.archive.opening()
        {
            return Err("Wait for file operations, Properties changes, saves, storage/network requests and archive opens before starting a plugin action.".into());
        }
        self.plugins.action_admission()
    }

    pub(super) fn start_plugin(
        &mut self,
        action: mp::Action,
        plugin_dir: PathBuf,
        items: Vec<mp::Item>,
        dir: PathBuf,
    ) {
        if let Err(error) = self.plugin_action_allowed() {
            self.notify(error);
            return;
        }
        let title = action.title.clone();
        let intent = Intent {
            action,
            plugin_dir,
            items,
            dir,
        };
        match self.plugins.start_action(intent, &wake(&self.ctx)) {
            Ok(()) => self.notify(format!("Running {title}\u{2026}")),
            Err(error) => self.notify(error),
        }
    }

    pub(crate) fn poll_plugin_actions(&mut self) -> Vec<String> {
        let Some(mut update) = self.plugins.poll_actions() else {
            return Vec::new();
        };
        if update.failed && (self.ops.quitting || self.ops.confirm_quit) {
            self.cancel_quit();
            update.notices.push(
                "Closing paused because a plugin action failed. Inspect its outcome before retrying or closing.".into()
            );
        }
        if let Some(Ok(text)) = &update.result {
            let output = update.intent.output(text);
            if let Some(text) = output.clipboard {
                self.ctx.copy_text(text);
            }
            update.notices.extend(output.notice);
        }
        if let Some(changes) = update.changes() {
            self.folder_sizes_changed(&changes);
            self.refresh_changed_panes(&changes, &[]);
        }
        update.notices
    }
}
