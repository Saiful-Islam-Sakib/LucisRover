use super::{
    actions::Intent,
    management::{Kind, Request},
    state::{Confirm, PageAction},
    view::{self, ActionRef},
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
        if let Err(error) = self
            .features
            .plugins
            .scan(plugins_dir(), notify, &wake(&self.ctx))
        {
            self.notify(error);
        }
    }

    pub(crate) fn plugins_sync(&mut self) {
        self.features
            .plugins
            .sync(&self.preferences.settings.plugins_enabled);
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
            .features
            .plugins
            .start_management(Request { kind, root }, &wake(&self.ctx))
        {
            Ok(()) => self.notify(notice),
            Err(error) => self.notify(error),
        }
    }

    pub(super) fn plugin_action_allowed(&self) -> Result<(), String> {
        if let Some(reason) = self.mutation_reason(crate::app::Mutation::Plugin) {
            return Err(reason.into());
        }
        self.features.plugins.action_admission()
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
        match self.features.plugins.start_action(intent, &wake(&self.ctx)) {
            Ok(()) => self.notify(format!("Running {title}\u{2026}")),
            Err(error) => self.notify(error),
        }
    }

    pub(crate) fn poll_plugin_work(&mut self) -> Vec<String> {
        let mut notices = self.poll_plugin_actions();
        if let Some(mut update) = self.features.plugins.poll_management() {
            for id in update.report.installed {
                if !self.preferences.settings.plugins_enabled.contains(&id) {
                    self.preferences.settings.plugins_enabled.push(id);
                }
            }
            if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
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
                && !self.features.plugins.requests_blocked()
            {
                self.presentation.settings_open = false;
                self.open_tab(side, folder, true);
            }
            if let Err(error) = self
                .features
                .plugins
                .refresh_after_management(update.root, &wake(&self.ctx))
            {
                update.notices.push(error);
            }
            notices.extend(update.notices);
        }
        let update = self.features.plugins.poll_discovery();
        if update.changed {
            self.plugins_sync();
        }
        notices.extend(update.notices);
        notices
    }

    fn poll_plugin_actions(&mut self) -> Vec<String> {
        let Some(mut update) = self.features.plugins.poll_actions() else {
            return Vec::new();
        };
        if update.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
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

impl App {
    /// Items an action started from `place` works on: the selection, or the current folder
    /// when nothing is selected (always the folder for the background menu).
    fn plugin_items(&self, s: usize, place: mp::Place) -> Vec<mp::Item> {
        let sel: Vec<mp::Item> = if place == mp::Place::Background {
            Vec::new()
        } else {
            self.pane(s)
                .selected_entries()
                .map(|e| mp::Item {
                    path: e.path.clone(),
                    is_dir: e.is_dir,
                })
                .collect()
        };
        if !sel.is_empty() || place == mp::Place::Context {
            return sel;
        }
        self.current(s)
            .map(|d| {
                vec![mp::Item {
                    path: d,
                    is_dir: true,
                }]
            })
            .unwrap_or_default()
    }

    pub(crate) fn run_plugin(&mut self, r: &ActionRef, place: mp::Place) {
        if let Err(error) = self.plugin_action_allowed() {
            self.notify(error);
            return;
        }
        let s = self.navigation.active;
        let plugins = self.features.plugins.active.clone();
        let found = plugins.iter().find_map(|p| {
            let m = p.ok().filter(|m| m.id == r.plugin)?;
            let a = m.actions.iter().find(|a| a.id == r.action)?;
            Some((p.dir.clone(), a.clone()))
        });
        let Some((plugin_dir, action)) = found else {
            self.notify("That plugin isn't turned on any more.");
            return;
        };
        let Some(dir) = self.current(s) else {
            self.notify(format!("{} needs a folder.", action.title));
            return;
        };
        let mut items = self.plugin_items(s, place);
        if action.targets == mp::Targets::None {
            items.clear();
        }
        if !mp::applies(&action, &items) {
            self.notify(format!(
                "{} doesn't work on {}.",
                action.title,
                if items.is_empty() {
                    "nothing selected".to_owned()
                } else {
                    "the selected items".to_owned()
                }
            ));
            return;
        }
        if let Some(text) = &action.confirm {
            self.features.plugins.confirm = Some(Confirm {
                text: text.replace("{count}", &items.len().max(1).to_string()),
                action,
                plugin_dir,
                items,
                dir,
            });
            return;
        }
        self.start_plugin(action, plugin_dir, items, dir);
    }

    pub(crate) fn plugin_dialogs(&mut self, ctx: &egui::Context) {
        match view::show(ctx, &self.features.plugins) {
            Some(view::DialogAction::Cancel) => self.features.plugins.confirm = None,
            Some(view::DialogAction::Continue) => {
                if let Some(c) = self.features.plugins.confirm.take() {
                    self.start_plugin(c.action, c.plugin_dir, c.items, c.dir);
                }
            }
            None => {}
        }
    }
}
