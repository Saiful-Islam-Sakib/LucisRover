//! Application integration for bounded feature rendering and outcomes.

use super::{
    state::*,
    view::{self, RemoveAction, recovery::RecoveryAction},
};
use crate::{
    app::App,
    cloud::{self, Change, Conn, FieldKind, Kind, Status},
};
use egui::Ui;
use std::collections::BTreeMap;

impl App {
    /// Detects rclone/WinFsp and reconnects "connect at startup" drives.
    pub(crate) fn cloud_start(&mut self) {
        if !self.preferences.settings.cloud_enabled {
            return;
        }
        let result = match self.features.cloud.startup_connections() {
            Ok(conns) => self
                .features
                .cloud
                .svc
                .begin_startup()
                .and_then(|cancel| self.features.cloud.discovery.startup(conns, cancel)),
            Err(_) => self.features.cloud.refresh_tools(),
        };
        if let Err(error) = result {
            self.notify(error);
        }
    }

    /// Per frame: opens drives that just connected and refreshes the drive list when a cloud
    /// drive comes or goes.
    pub(crate) fn cloud_tick(&mut self) {
        let mounts = self.features.cloud.mounts.poll();
        if mounts.failed && (self.features.ops.quitting || self.features.ops.confirm_quit) {
            self.cancel_quit();
            // Keep the close screen up: it names the held drive and offers Disconnect anyway.
            self.features.ops.confirm_quit = true;
        }
        for notice in mounts.notices {
            self.notify(notice);
        }
        let discovery = self.features.cloud.discovery.poll();
        for notice in discovery.notices {
            self.notify(notice);
        }
        if let Some((conns, cancel)) = discovery.startup
            && self.preferences.settings.cloud_enabled
            && !self.features.ops.quitting
            && self.features.cloud.metadata_ready().is_ok()
        {
            for conn in conns {
                if let Err(error) = self.features.cloud.connect(conn, Some(cancel.clone())) {
                    self.notify(error);
                }
            }
        }
        if let Some(update) = self.features.cloud.poll_configuration() {
            if let Some(notice) = update.notice {
                self.notify(notice);
            }
            if let Some(error) = update.error {
                if update.pause_close && self.features.ops.quitting {
                    self.cancel_quit();
                }
                if let Some(dialog) = &mut self.features.cloud.dialog {
                    dialog.error = Some(error.clone());
                    dialog.error_shown = false;
                }
                self.notify(error);
            }
            if let Some(change) = update.completed {
                match change {
                    Change::Save { connection, .. } => {
                        self.features.cloud.dialog = None;
                        if !self.features.ops.quitting
                            && self.features.cloud.configuration_admission().is_ok()
                        {
                            if !self.preferences.settings.cloud_enabled {
                                self.notify(format!(
                                    "Saved {}. Cloud connections are disabled; enable them in Settings › Appearance to connect.",
                                    connection.name
                                ));
                            } else if self.features.cloud.tools().ready() {
                                self.features.cloud.open_when_ready =
                                    Some((self.navigation.active, connection.id.clone()));
                                if let Err(error) = self.features.cloud.connect(connection, None) {
                                    self.features.cloud.open_when_ready = None;
                                    self.notify(error);
                                }
                            } else {
                                self.notify(format!(
                                    "Saved {}. Install WinFsp to show it as a drive.",
                                    connection.name
                                ));
                            }
                        }
                    }
                    Change::Remove { connection } => {
                        self.features.cloud.seen.remove(&connection.id);
                        self.features.cloud.open_when_ready = None;
                    }
                }
            }
        }
        let mut changed = false;
        let mut failed = Vec::new();
        for c in &self.features.cloud.conns {
            let s = self.features.cloud.status(&c.id);
            let before = self.features.cloud.seen.get(&c.id);
            if before != Some(&s) {
                let was_on = matches!(before, Some(Status::On(_)));
                if was_on != matches!(s, Status::On(_)) {
                    changed = true;
                }
                if let Status::Error(e) = &s {
                    failed.push((c.id.clone(), c.name.clone(), e.clone()));
                }
                self.features.cloud.seen.insert(c.id.clone(), s);
            }
        }
        if changed {
            self.load_places();
        }
        if let Some((side, id)) = self.features.cloud.open_when_ready.clone() {
            match self.features.cloud.status(&id) {
                Status::On(root) => {
                    self.features.cloud.open_when_ready = None;
                    self.navigate(side, root);
                }
                Status::Error(_) | Status::Off => self.features.cloud.open_when_ready = None,
                Status::Connecting | Status::Disconnecting | Status::Draining { .. } => {}
            }
        }
        for (_, name, e) in failed {
            self.notify(format!("{name}: {e}"));
        }
    }

    /// The sidebar's CLOUD section.
    pub(crate) fn cloud_section(
        &self,
        ui: &mut Ui,
        current: Option<&std::path::PathBuf>,
    ) -> Option<CloudAction> {
        view::section(ui, &self.features.cloud, current)
    }

    pub(crate) fn cloud_action(&mut self, a: CloudAction) {
        if !matches!(
            a,
            CloudAction::Reload
                | CloudAction::ShowSettings
                | CloudAction::AskStartOver
                | CloudAction::CancelStartOver
                | CloudAction::StartOver
                | CloudAction::RecheckTools
                | CloudAction::RetrySave
                | CloudAction::RecoverSave
                | CloudAction::ShowRecovery
                | CloudAction::Recheck
                | CloudAction::ResolveKnown
                | CloudAction::ReviewRecovery
                | CloudAction::Open(_)
                | CloudAction::Disconnect(_)
        ) && let Err(error) = self.features.cloud.metadata_ready()
        {
            self.notify(error);
            return;
        }
        let s = self.navigation.active;
        match a {
            CloudAction::RecheckTools => {
                if let Err(error) = self.features.cloud.refresh_tools() {
                    self.notify(error);
                }
            }
            CloudAction::ShowSettings => match cloud::settings_file() {
                Ok(file) => {
                    if let Some(dir) = file.parent() {
                        self.navigate(s, dir.to_owned());
                    }
                }
                Err(error) => self.notify(error),
            },
            CloudAction::AskStartOver => self.features.cloud.confirm_start_over = true,
            CloudAction::CancelStartOver => self.features.cloud.confirm_start_over = false,
            CloudAction::StartOver => match self.features.cloud.start_over() {
                Ok(folder) => self.notify(format!(
                    "Started over with no cloud connections. The unreadable file was kept in {}.",
                    folder.display()
                )),
                Err(error) => self.notify(error),
            },
            CloudAction::Reload => match self.features.cloud.reload() {
                Ok(()) => self.notify("Cloud connections reloaded. Connect a drive when ready."),
                Err(error) => self.notify(error),
            },
            CloudAction::RetrySave => match self.features.cloud.retry_persistence() {
                Ok(()) => self.notify("Cloud connections saved. Connect a drive when ready."),
                Err(error) => self.notify(error),
            },
            CloudAction::RecoverSave => match self.features.cloud.recover_persistence() {
                Ok(path) => self.notify(format!(
                    "Pending cloud settings preserved at {}. Both snapshots were kept; cloud auto-connect is paused.",
                    path.display()
                )),
                Err(error) => self.notify(error),
            },
            CloudAction::ShowRecovery => {
                if let Some(parent) = self.features.cloud.recovery_path()
                    .or_else(|| self.features.cloud.snapshot_archives().map(|files| files.live.as_path()))
                    .and_then(std::path::Path::parent)
                {
                    self.navigate(s, parent.to_owned());
                }
            }
            CloudAction::Recheck | CloudAction::ResolveKnown => {
                let apply = matches!(a, CloudAction::ResolveKnown);
                if self.services.components.installing() {
                    self.notify("Wait for component installation before checking cloud configuration.");
                } else if let Err(error) = self.features.cloud.reconcile_known(
                    apply, &crate::ui::repaint::wake(&self.ctx)
                ) {
                    self.notify(error);
                }
            }
            CloudAction::ReviewRecovery => {
                match self.cloud_change_admission().and_then(|()| self.features.cloud.review_recovery(
                    &crate::ui::repaint::wake(&self.ctx)
                )) {
                    Ok(()) => {}
                    Err(error) => self.notify(error),
                }
            }
            CloudAction::Open(id) => {
                if let Status::On(root) = self.features.cloud.status(&id) {
                    self.navigate(s, root);
                }
            }
            CloudAction::Connect(id) => {
                if self.services.components.installing() {
                    self.notify("Wait for component installation before connecting cloud drives.");
                    return;
                }
                let Some(c) = self.features.cloud.get(&id).cloned() else {
                    return;
                };
                if !self.features.cloud.tools().ready() {
                    // The dialog shows what's missing and offers to install it.
                    self.open_cloud_dialog(Some(&id));
                    return;
                }
                self.features.cloud.open_when_ready = Some((s, id));
                if let Err(error) = self.features.cloud.connect(c, None) {
                    self.features.cloud.open_when_ready = None;
                    self.notify(error);
                }
            }
            CloudAction::Disconnect(id) => {
                if self
                    .features.cloud
                    .open_when_ready
                    .as_ref()
                    .is_some_and(|(_, w)| *w == id)
                {
                    self.features.cloud.open_when_ready = None;
                }
                if let Err(error) = self.features.cloud.mounts.disconnect(&id) {
                    self.notify(error);
                }
            }
            CloudAction::DisconnectAnyway(id) => {
                if let Err(error) = self.features.cloud.mounts.disconnect_anyway(&id) {
                    self.notify(error);
                }
            }
            CloudAction::ForceDisconnect(id) => {
                if let Err(error) = self.features.cloud.mounts.force_disconnect(&id) {
                    self.notify(error);
                }
            }
            CloudAction::Edit(id) => self.open_cloud_dialog(Some(&id)),
            CloudAction::Remove(id) => self.features.cloud.remove = Some(id),
            CloudAction::Add => self.open_cloud_dialog(None),
        }
    }

    pub(crate) fn open_cloud_dialog(&mut self, edit: Option<&str>) {
        if let Err(error) = self.features.cloud.metadata_ready() {
            self.notify(error);
            return;
        }
        if let Err(error) = self.features.cloud.refresh_tools() {
            self.notify(error);
        }
        let conn = edit.and_then(|id| self.features.cloud.get(id)).cloned();
        let mut letters = crate::network::free_letters();
        if let Some(l) = conn.as_ref().and_then(|c| c.letter)
            && !letters.contains(&l)
        {
            letters.push(l);
            letters.sort_by(|a, b| b.cmp(a));
        }
        let d = match conn {
            Some(c) => CloudDialog {
                picking: false,
                kind: c.kind,
                edit: Some(c.id.clone()),
                name: c.name.clone(),
                values: c.values.clone(),
                root: c.root.clone(),
                letter: c.letter,
                letters,
                use_folder: c.folder.is_some(),
                folder: c
                    .folder
                    .as_ref()
                    .map(|f| f.display().to_string())
                    .unwrap_or_default(),
                automount: c.automount,
                read_only: c.read_only,
                sign_in: false,
                error: None,
                error_shown: false,
                focus: 3,
            },
            None => CloudDialog {
                picking: true,
                kind: Kind::Sftp,
                edit: None,
                name: String::new(),
                values: BTreeMap::new(),
                root: String::new(),
                letter: None,
                letters,
                // New connections mount as a folder, like OneDrive's own; a letter is a choice.
                use_folder: true,
                folder: String::new(),
                automount: true,
                read_only: false,
                sign_in: false,
                error: None,
                error_shown: false,
                focus: 0,
            },
        };
        self.features.cloud.dialog = Some(d);
    }

    pub(crate) fn cloud_dialogs(&mut self, ctx: &egui::Context) {
        if self.features.cloud.recovery_dialog.is_some() {
            self.cloud_recovery_dialog(ctx);
        } else if self.features.cloud.remove.is_some() {
            self.cloud_remove_dialog(ctx);
        } else if self.features.cloud.dialog.is_some() {
            self.cloud_dialog(ctx);
        }
    }

    fn cloud_remove_dialog(&mut self, ctx: &egui::Context) {
        let Some(id) = self.features.cloud.remove.clone() else {
            return;
        };
        let name = self
            .features
            .cloud
            .get(&id)
            .map(|c| c.name.clone())
            .unwrap_or_default();

        let action = view::remove_dialog(ctx, &name);
        if matches!(action, Some(RemoveAction::Remove)) {
            match self.features.cloud.get(&id).cloned() {
                Some(connection) => {
                    match self.cloud_begin_change(
                        Change::Remove { connection },
                        BTreeMap::new(),
                        false,
                    ) {
                        Ok(()) => self.features.cloud.remove = None,
                        Err(error) => self.notify(error),
                    }
                }
                None => self
                    .notify("That cloud connection is no longer available; nothing was removed."),
            }
        } else if matches!(action, Some(RemoveAction::Cancel)) {
            self.features.cloud.remove = None;
        }
    }

    fn cloud_dialog(&mut self, ctx: &egui::Context) {
        let tools = self.features.cloud.tools().clone();
        let installing = self.services.components.installing();
        let install_progress = installing
            .then(|| self.services.components.state.busy.clone())
            .flatten();
        let install_result = self.services.components.state.installation_result.clone();
        let taken: Vec<String> = self
            .features
            .cloud
            .conns
            .iter()
            .map(|c| c.name.clone())
            .collect();
        let busy = self.features.cloud.configuration_running();
        let progress = self
            .features
            .cloud
            .configuration_progress()
            .map(str::to_owned);
        let Some(d) = &mut self.features.cloud.dialog else {
            return;
        };

        let view::DialogOutcome {
            save,
            close,
            install,
            cancel_steps,
        } = view::dialog(
            ctx,
            d,
            view::DialogEnv {
                tools,
                installing,
                install_progress,
                install_result,
                requests_blocked: self.services.components.state.requests_blocked,
                taken,
                busy,
                progress,
                discovery_error: self.features.cloud.discovery.error(),
            },
        );
        if cancel_steps {
            self.features.cloud.cancel_configuration();
        }
        if install && !installing {
            let result = self
                .features
                .cloud
                .configuration_admission()
                .and_then(|()| {
                    self.try_component_action(crate::tools::Action::InstallMissing(
                        &crate::tools::Comp::CLOUD,
                    ))
                });
            if let Some(dialog) = &mut self.features.cloud.dialog {
                dialog.error = result.err();
                dialog.error_shown = false;
            }
        }
        let Some(d) = &mut self.features.cloud.dialog else {
            return;
        };
        if close && !busy {
            self.features.cloud.dialog = None;
            return;
        }
        if save
            || (!d.picking
                && !busy
                && !installing
                && ctx.input(|i| i.key_pressed(egui::Key::Enter))
                && !ctx.memory(|m| m.focused().is_some()))
        {
            self.cloud_submit();
        }
    }

    fn cloud_submit(&mut self) {
        if let Err(error) = self.features.cloud.metadata_ready() {
            self.notify(error);
            return;
        }
        let tools = self.features.cloud.tools().clone();
        let ids: Vec<Conn> = self.features.cloud.conns.clone();
        let Some(d) = &mut self.features.cloud.dialog else {
            return;
        };
        let editing = d.edit.is_some();
        if let Err(e) = cloud::validate(d.kind, &d.name, &d.values, &d.root, editing) {
            d.error = Some(e);
            return;
        }
        let name = d.name.trim().to_owned();
        if ids
            .iter()
            .any(|c| c.name.eq_ignore_ascii_case(&name) && Some(&c.id) != d.edit.as_ref())
        {
            d.error = Some(format!("There's already a connection called \"{name}\"."));
            return;
        }
        if tools.rclone.is_none() {
            d.error = Some("Install rclone first (the button above).".into());
            return;
        }
        let mut values = BTreeMap::new();
        let mut secrets = BTreeMap::new();
        for f in d.kind.fields() {
            let v = d
                .values
                .get(f.key)
                .map(|s| cloud::configuration_value(f.key, s).to_owned())
                .unwrap_or_default();
            if f.kind == FieldKind::Secret {
                if !v.is_empty() {
                    secrets.insert(f.key.to_owned(), v);
                }
            } else {
                values.insert(f.key.to_owned(), v);
            }
        }
        let id = if let Some(id) = &d.edit {
            id.clone()
        } else {
            match cloud::new_id(&ids) {
                Ok(id) => id,
                Err(error) => {
                    d.error = Some(error);
                    return;
                }
            }
        };
        let folder = if d.use_folder {
            let typed = d.folder.trim();
            let folder = if typed.is_empty() {
                cloud::default_folder(&name)
            } else {
                Some(std::path::PathBuf::from(typed))
            };
            match folder {
                Some(folder) if folder.is_absolute() && folder.parent().is_some() => Some(folder),
                _ => {
                    d.error = Some(
                        "Enter a full folder path, such as C:\\Users\\you\\Cloud drives\\Files."
                            .into(),
                    );
                    return;
                }
            }
        } else {
            None
        };
        let conn = Conn {
            id,
            name,
            kind: d.kind,
            values,
            root: d.root.trim().to_owned(),
            letter: d.letter,
            folder,
            automount: d.automount,
            read_only: d.read_only,
        };
        let sign_in = d.sign_in;
        d.error = None;
        let previous = self.features.cloud.get(&conn.id).cloned();
        if let Err(error) = self.cloud_begin_change(
            Change::Save {
                previous,
                connection: conn,
            },
            secrets,
            sign_in,
        ) && let Some(dialog) = &mut self.features.cloud.dialog
        {
            dialog.error = Some(error);
            dialog.error_shown = false;
        }
    }

    fn cloud_begin_change(
        &mut self,
        change: Change,
        secrets: BTreeMap<String, String>,
        sign_in: bool,
    ) -> Result<(), String> {
        self.cloud_change_admission()?;
        self.features.cloud.start_configuration(
            change,
            secrets,
            sign_in,
            &crate::ui::repaint::wake(&self.ctx),
        )
    }

    fn cloud_change_admission(&self) -> Result<(), String> {
        if let Some(reason) = self.mutation_reason(crate::app::Mutation::CloudConfiguration) {
            return Err(reason.into());
        }
        Ok(())
    }

    pub(super) fn cloud_recovery_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.features.cloud.recovery_dialog else {
            return;
        };
        let action = view::recovery::show(ctx, dialog);
        if matches!(action, Some(RecoveryAction::Apply)) {
            match self.cloud_change_admission().and_then(|()| {
                self.features
                    .cloud
                    .resolve_recovery(&crate::ui::repaint::wake(&self.ctx))
            }) {
                Ok(()) => {}
                Err(error) => self.notify(error),
            }
        } else if matches!(action, Some(RecoveryAction::Cancel)) {
            self.features.cloud.recovery_dialog = None;
        }
    }
}
