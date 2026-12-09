use super::{
    actions::Intent,
    management::{Kind, Request},
    state::PageAction,
};
use crate::{
    app::App,
    services::{operation_changes::Changes, plugins::plugins_dir},
    ui::repaint::wake,
};
use lucis_rover_plugins as mp;
use std::path::PathBuf;

impl App {
    pub(crate) fn plugins_scan(&mut self) {
        self.request_plugin_scan(false);
    }

    fn request_plugin_scan(&mut self, notify: bool) {
        if let Err(error) = self.plugins.scan(plugins_dir(), notify, &wake(&self.ctx)) {
            self.notify(error);
        }
    }

    pub(crate) fn plugins_sync(&mut self) {
        self.plugins.sync(&self.settings.plugins_enabled);
    }

    pub(crate) fn plugin_page_action(&mut self, action: PageAction) {
        let kind = match action {
            PageAction::Reload => {
                self.request_plugin_scan(true);
                return;
            }
            PageAction::OpenFolder => Kind::Folder {
                side: self.navigation.active,
            },
            PageAction::InstallSamples => Kind::Samples,
        };
        if let Err(error) = self.plugin_action_allowed() {
            self.notify(error);
            return;
        }
        let Some(root) = plugins_dir() else {
            self.notify("Couldn't determine the settings/plugins folder.");
            return;
        };
        let notice = match kind {
            Kind::Folder { .. } => "Creating the plugins folder...",
            Kind::Samples => "Installing sample plugins...",
        };
        match self
            .plugins
            .start_management(Request { kind, root }, &wake(&self.ctx))
        {
            Ok(()) => self.notify(notice),
            Err(error) => self.notify(error),
        }
    }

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
            || self.components.installing()
            || self.cloud.configuration_running()
        {
            return Err("Wait for file operations, Properties changes, saves, storage/network/cloud requests, archive opens and component installations before starting a plugin action.".into());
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

    pub(crate) fn poll_plugin_work(&mut self) -> Vec<String> {
        let mut notices = self.poll_plugin_actions();
        if let Some(mut update) = self.plugins.poll_management() {
            for id in update.report.installed {
                if !self.settings.plugins_enabled.contains(&id) {
                    self.settings.plugins_enabled.push(id);
                }
            }
            if update.failed && (self.ops.quitting || self.ops.confirm_quit) {
                self.cancel_quit();
                update.notices.push(
                    "Closing paused because a plugin installation/folder request failed. Inspect its outcome before retrying or closing.".into()
                );
            }
            let mut changes = Changes::default();
            changes.include(&update.root);
            self.folder_sizes_changed(&changes);
            self.refresh_changed_panes(&changes, &[]);
            if let Some((side, folder)) = update.folder
                && !self.plugins.requests_blocked()
            {
                self.settings_open = false;
                self.open_tab(side, folder, true);
            }
            if let Err(error) = self
                .plugins
                .refresh_after_management(update.root, &wake(&self.ctx))
            {
                update.notices.push(error);
            }
            notices.extend(update.notices);
        }
        let update = self.plugins.poll_discovery();
        if update.changed {
            self.plugins_sync();
        }
        notices.extend(update.notices);
        notices
    }

    fn poll_plugin_actions(&mut self) -> Vec<String> {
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
