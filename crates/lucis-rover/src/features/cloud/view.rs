//! Cloud connections UI: the sidebar CLOUD section, the add/edit dialog (provider tiles, then a
//! form), the rclone/WinFsp install banner and the remove confirmation.

use std::collections::BTreeMap;

use eframe::egui::{
    self, Color32, FontId, Id, Modal, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

use crate::{
    app::App,
    cloud::{self, Change, Conn, FieldKind, Kind, Status},
    fonts,
    theme::{self, Theme, glyph},
    ui::widgets::{field, ghost_button, primary_button, secret_field, switch},
};

use super::state::*;
pub(crate) use super::state::{CloudAction, CloudState};

mod recovery;

const GREEN: Color32 = Color32::from_rgb(52, 199, 89);

const FIELD_W: f32 = 330.0;

pub(crate) fn kind_glyph(k: Kind) -> char {
    match k {
        Kind::Sftp | Kind::Ftp => glyph::SERVER,
        Kind::WebDav => glyph::GLOBE,
        _ => glyph::CLOUD,
    }
}

fn status_text(s: &Status) -> String {
    match s {
        Status::Off => "Not connected".into(),
        Status::Connecting => "Connecting…".into(),
        Status::Disconnecting => "Disconnecting…".into(),
        Status::Draining { queued, uploading } => {
            format!("Waiting for cached uploads: {queued} queued, {uploading} active")
        }
        Status::On(l) => format!("Connected as {l}:"),
        Status::Error(e) => e.clone(),
    }
}

impl App {
    /// Detects rclone/WinFsp and reconnects "connect at startup" drives.
    pub(crate) fn cloud_start(&mut self) {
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
        }
        for notice in mounts.notices {
            self.notify(notice);
        }
        let discovery = self.features.cloud.discovery.poll();
        for notice in discovery.notices {
            self.notify(notice);
        }
        if let Some((conns, cancel)) = discovery.startup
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
                            if self.features.cloud.tools().ready() {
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
                Status::On(l) => {
                    self.features.cloud.open_when_ready = None;
                    self.navigate(side, cloud::drive_root(l));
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
        let t = Theme::get(ui.ctx());
        let mut action = None;
        if let Some(error) = &self.features.cloud.load_error {
            ui.add(egui::Label::new(RichText::new(error).color(t.danger)).wrap());
            if ui.button("Retry cloud connections").clicked() {
                action = Some(CloudAction::Reload);
            }
            return action;
        }
        if let Some(error) = self.features.cloud.discovery.error() {
            ui.add(egui::Label::new(RichText::new(error).color(t.danger)).wrap());
            if ui.button("Recheck cloud prerequisites").clicked() {
                action = Some(CloudAction::RecheckTools);
            }
        }
        if let Some(warning) = self
            .features
            .cloud
            .metadata
            .as_ref()
            .and_then(cloud::Metadata::recovery_warning)
        {
            ui.add(egui::Label::new(RichText::new(warning).color(t.warn)).wrap());
        }
        if let Some(progress) = self.features.cloud.configuration_progress() {
            ui.horizontal_wrapped(|ui| {
                ui.spinner();
                ui.label(progress);
            });
        }
        if let Some(error) = self.features.cloud.configuration_error() {
            ui.add(egui::Label::new(RichText::new(error).color(t.danger)).wrap());
        }
        if let Some(record) = self.features.cloud.pending_change()
            && !self.features.cloud.configuration_running()
        {
            ui.add(egui::Label::new(RichText::new(
                "A cloud configuration request requires reconciliation. Automatic connections are paused; its intent and any known receipt were kept."
            ).color(t.warn)).wrap());
            if ui.button("Recheck backend").on_hover_text(
                "Read existing encrypted configuration only. This does not initialize keys, replay writes, connect, or verify passwords/accounts."
            ).clicked() {
                action = Some(CloudAction::Recheck);
            }
            if matches!(record.receipt, Some(cloud::Receipt::Saved | cloud::Receipt::Deleted | cloud::Receipt::Unchanged))
                && self.features.cloud.recovery_path().is_none()
                && ui.button("Apply known receipt offline").on_hover_text(
                    "Recheck the known outcome, apply metadata only, and disable automatic connections. Backend writes are never replayed."
                ).clicked()
            {
                action = Some(CloudAction::ResolveKnown);
            }
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Checks compare public settings, not passwords or the signed-in account.",
                    )
                    .color(t.muted),
                )
                .wrap(),
            );
        }
        if let Some(message) = self.features.cloud.reconciliation_message() {
            ui.add(egui::Label::new(RichText::new(message).color(t.muted)).wrap());
        }
        if let Some(error) = &self.features.cloud.persistence_error {
            ui.add(egui::Label::new(RichText::new(error).color(t.danger)).wrap());
            if ui.button("Retry saving cloud connections").clicked() {
                action = Some(CloudAction::RetrySave);
            }
            if ui.button("Preserve a recovery snapshot").on_hover_text(
                "Keep pending settings beside cloud.json without replacing it. Reconciliation is still required; exporting does not bypass live close protection."
            ).clicked() {
                action = Some(CloudAction::RecoverSave);
            }
        }
        if let Some(path) = self.features.cloud.recovery_path() {
            ui.add(egui::Label::new(RichText::new(
                "Cloud recovery is pending. Automatic connections and configuration changes are paused."
            ).color(t.warn)).wrap());
            if ui
                .button("Show recovery folder")
                .on_hover_text(path.display().to_string())
                .clicked()
            {
                action = Some(CloudAction::ShowRecovery);
            }
        }
        if (self.features.cloud.recovery_path().is_some()
            || self.features.cloud.pending_change().is_some()
            || self.features.cloud.persistence_pending())
            && !self.features.cloud.configuration_running()
            && ui.button("Review retained snapshots").on_hover_text(
                "Choose a version with immutable archives of all inputs, or explicitly remove unresolved shortcuts without changing the backend."
            ).clicked()
        {
            action = Some(CloudAction::ReviewRecovery);
        }
        if let Some(files) = self.features.cloud.snapshot_archives() {
            let primary = files.primary.as_ref().map_or_else(
                || "previously missing".into(),
                |path| path.display().to_string(),
            );
            if ui.button("Show preserved snapshots").on_hover_text(format!(
                "Last confirmed recovery.\nOriginal primary: {primary}\nRecovery copy: {}\nAccepted snapshot: {}",
                files.recovery.display(), files.live.display()
            )).clicked() {
                action = Some(CloudAction::ShowRecovery);
            }
        }
        if self.features.cloud.conns.is_empty() {
            let (resp, _) = crate::navtree::tree_row(
                ui,
                0,
                glyph::ADD,
                "Add cloud connection…",
                false,
                None,
                crate::navtree::Expand::Leaf,
                false,
            );
            if resp
                .on_hover_text(
                    "SFTP, FTP, WebDAV, S3, Google Drive, OneDrive or Dropbox as a drive letter",
                )
                .clicked()
            {
                action = Some(CloudAction::Add);
            }
            return action;
        }
        let cur_letter = current.and_then(|p| cloud::letter_of(p));
        for c in &self.features.cloud.conns {
            let st = self.features.cloud.status(&c.id);
            let badge = match &st {
                Status::On(l) => Some(format!("{l}:")),
                Status::Connecting | Status::Disconnecting | Status::Draining { .. } => {
                    Some("…".to_owned())
                }
                _ => None,
            };
            let active = matches!(st, Status::On(l) if Some(l) == cur_letter);
            let (resp, _) = crate::navtree::tree_row(
                ui,
                0,
                kind_glyph(c.kind),
                &c.name,
                active,
                badge.as_deref(),
                crate::navtree::Expand::Leaf,
                false,
            );
            let dot = match &st {
                Status::On(_) => Some(GREEN),
                Status::Connecting | Status::Disconnecting | Status::Draining { .. } => {
                    Some(t.warn)
                }
                Status::Error(_) => Some(t.danger),
                Status::Off => None,
            };
            if let Some(color) = dot {
                let at = Pos2::new(resp.rect.left() + 35.0, resp.rect.center().y + 5.0);
                ui.painter().circle_filled(at, 3.5, color);
                ui.painter()
                    .circle_stroke(at, 3.5, Stroke::new(1.0, t.surface));
            }
            if resp.clicked() && !matches!(st, Status::Disconnecting | Status::Draining { .. }) {
                action = Some(match st {
                    Status::On(_) => CloudAction::Open(c.id.clone()),
                    _ => CloudAction::Connect(c.id.clone()),
                });
            }
            resp.on_hover_text(format!("{}\n{}", c.summary(), status_text(&st)))
                .context_menu(|ui| {
                    match st {
                        Status::On(_) => {
                            if ui.button(theme::mi("Open")).clicked() {
                                action = Some(CloudAction::Open(c.id.clone()));
                            }
                            if ui.button(theme::mi("Disconnect")).clicked() {
                                action = Some(CloudAction::Disconnect(c.id.clone()));
                            }
                        }
                        Status::Connecting => {
                            if ui.button(theme::mi("Cancel")).clicked() {
                                action = Some(CloudAction::Disconnect(c.id.clone()));
                            }
                        }
                        Status::Disconnecting => {
                            ui.add_enabled(false, egui::Button::new("Disconnecting…"));
                        }
                        Status::Draining { .. } => {
                            ui.add_enabled(false, egui::Button::new("Waiting for cached uploads…"));
                        }
                        Status::Error(_) if self.features.cloud.mounts.retained(&c.id) => {
                            if ui.button(theme::mi("Retry disconnect")).clicked() {
                                action = Some(CloudAction::Disconnect(c.id.clone()));
                            }
                        }
                        _ => {
                            if ui.button(theme::mi("Connect")).clicked() {
                                action = Some(CloudAction::Connect(c.id.clone()));
                            }
                        }
                    }
                    if ui.button(theme::mi("Edit…")).clicked() {
                        action = Some(CloudAction::Edit(c.id.clone()));
                    }
                    if ui.button(theme::mi("Remove…")).clicked() {
                        action = Some(CloudAction::Remove(c.id.clone()));
                    }
                    ui.separator();
                    if ui.button(theme::mi("Add cloud connection…")).clicked() {
                        action = Some(CloudAction::Add);
                    }
                });
        }
        action
    }

    pub(crate) fn cloud_action(&mut self, a: CloudAction) {
        if !matches!(
            a,
            CloudAction::Reload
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
                if let Status::On(l) = self.features.cloud.status(&id) {
                    self.navigate(s, cloud::drive_root(l));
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
        let t = Theme::get(ctx);
        let Some(id) = self.features.cloud.remove.clone() else {
            return;
        };
        let name = self
            .features
            .cloud
            .get(&id)
            .map(|c| c.name.clone())
            .unwrap_or_default();
        let (mut yes, mut no) = (false, false);
        let r = Modal::new(Id::unique("cloud-remove")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.heading(format!("Remove {name}?"));
            ui.add_space(4.0);
            ui.label(
                RichText::new(
                    "Disconnect its drive first. Its saved sign-in is deleted only after backend readback confirms removal. Files on the server aren't touched.",
                )
                .color(t.muted),
            );
            ui.add_space(16.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                    no = true;
                }
                ui.add_space(6.0);
                if primary_button(ui, &t, glyph::DELETE, "Remove").clicked() {
                    yes = true;
                }
            });
        });
        if yes {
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
        } else if no || r.should_close() {
            self.features.cloud.remove = None;
        }
    }

    fn cloud_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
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
        let (mut save, mut close, mut install, mut cancel_steps) = (false, false, false, false);
        let r = Modal::new(Id::unique("cloud-dialog")).show(ctx, |ui| {
            ui.set_width(540.0);
            ui.heading(match (&d.edit, d.picking) {
                (Some(_), _) => format!("Edit {}", d.name),
                (None, true) => "Add cloud connection".into(),
                (None, false) => format!("Add {}", d.kind.label()),
            });
            ui.label(
                RichText::new(
                    "It shows up as a drive letter, in this app and in every other program.",
                )
                .color(t.muted),
            );
            if tools.checked && !tools.ready() {
                ui.add_space(10.0);
                install = prereq_banner(
                    ui,
                    &t,
                    &tools,
                    install_progress.as_deref(),
                    !self.services.components.state.requests_blocked && !busy && !installing,
                );
            }
            if let Some(result) = &install_result {
                let (message, color) = match result {
                    Ok(message) => (message, t.muted),
                    Err(error) => (error, t.danger),
                };
                ui.add(egui::Label::new(RichText::new(message).color(color)).wrap());
            }
            if let Some(error) = self.features.cloud.discovery.error() {
                ui.add(egui::Label::new(RichText::new(error).color(t.danger)).wrap());
            }
            if d.picking && let Some(error) = &d.error {
                ui.add(egui::Label::new(RichText::new(error).color(t.danger)).wrap());
            }
            ui.add_space(12.0);
            // Keeps the buttons on screen in small windows; the body scrolls instead.
            let max_body =
                (ctx.content_rect().height() - ui.min_rect().height() - 150.0).max(120.0);
            let body = egui::ScrollArea::vertical()
                .max_height(max_body)
                .auto_shrink([false, true]);
            if d.picking {
                if let Some(k) = body.show(ui, |ui| provider_tiles(ui, &t)).inner {
                    d.kind = k;
                    d.picking = false;
                    d.values = k
                        .fields()
                        .iter()
                        .filter(|f| !f.default.is_empty())
                        .map(|f| (f.key.to_owned(), f.default.to_owned()))
                        .collect();
                    d.name = unique_name(k.label(), &taken);
                    d.focus = 3;
                    d.error = None;
                }
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                        close = true;
                    }
                });
                return;
            }
            let scroll_to_error = d.error.is_some() && !busy && !d.error_shown;
            body.show(ui, |ui| {
                ui.add_enabled_ui(!busy, |ui| form(ui, &t, d));
                if let Some(e) = &d.error {
                    ui.add_space(8.0);
                    let r = ui.horizontal(|ui| {
                        theme::paint_glyph(
                            ui,
                            ui.cursor().min + Vec2::new(7.0, 9.0),
                            glyph::WARNING,
                            12.0,
                            t.danger,
                        );
                        ui.add_space(20.0);
                        ui.add(egui::Label::new(RichText::new(e).color(t.danger)).wrap());
                    });
                    if scroll_to_error {
                        r.response.scroll_to_me(Some(egui::Align::Max));
                    }
                }
            });
            d.error_shown = d.error.is_some();
            ui.add_space(16.0);
            ui.horizontal(|ui| {
                if busy {
                    ui.add(egui::Spinner::new().size(16.0).color(t.accent));
                    let msg = progress.as_deref().unwrap_or("Preparing cloud configuration...");
                    ui.add(egui::Label::new(RichText::new(msg).color(t.muted)).wrap());
                } else if d.edit.is_none()
                    && ghost_button(ui, &t, Some(glyph::BACK), "Back", false).clicked()
                {
                    d.picking = true;
                    d.error = None;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if busy {
                        if ghost_button(ui, &t, None, "Cancel remaining steps", false)
                            .on_hover_text("Started configuration writes must finish. Cancelling remaining reads does not delete saved configuration.")
                            .clicked()
                        {
                            cancel_steps = true;
                        }
                        return;
                    }
                    if ghost_button(ui, &t, None, "Cancel", false).clicked() {
                        close = true;
                    }
                    ui.add_space(6.0);
                    let label = if d.edit.is_some() {
                        "Save"
                    } else if d.kind.oauth() {
                        "Sign in and connect"
                    } else {
                        "Connect"
                    };
                    ui.add_enabled_ui(!installing, |ui| {
                        if primary_button(ui, &t, glyph::CHECK, label).clicked() {
                            save = true;
                        }
                    });
                });
            });
        });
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
        if (close || r.should_close()) && !busy {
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
                .map(|s| s.trim().to_owned())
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
        let conn = Conn {
            id,
            name,
            kind: d.kind,
            values,
            root: d.root.trim().to_owned(),
            letter: d.letter,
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
        if let Some(reason) = self.features.ops.mutation_block_reason() {
            return Err(reason.into());
        }
        if self.features.ops.busy()
            || self.features.props.is_editing()
            || self.file_diff_saving()
            || self.features.storage.changing_storage()
            || self.features.network.connections_running()
            || self.features.archive.opening()
            || self.features.plugins.actions_running()
        {
            return Err("Wait for file operations, Properties changes, saves, storage/network requests, archive opens and plugin actions before changing cloud configuration.".into());
        }
        if self.services.components.installing() {
            return Err(
                "Wait for component installation before changing cloud configuration.".into(),
            );
        }
        Ok(())
    }
}

/// "Needs rclone and WinFsp" with an Install button. Returns true when Install was clicked.
fn prereq_banner(
    ui: &mut Ui,
    t: &Theme,
    tools: &cloud::Tools,
    progress: Option<&str>,
    enabled: bool,
) -> bool {
    let mut clicked = false;
    let missing: Vec<&str> = [
        (tools.rclone.is_none(), "rclone"),
        (!tools.winfsp, "WinFsp"),
    ]
    .iter()
    .filter(|(m, _)| *m)
    .map(|(_, n)| *n)
    .collect();
    let frame = egui::Frame::new()
        .fill(theme::mix(t.warn, Color32::TRANSPARENT, 0.86))
        .stroke(Stroke::new(
            1.0,
            theme::mix(t.warn, Color32::TRANSPARENT, 0.55),
        ))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 10));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::new(20.0, 20.0), Sense::hover());
            theme::paint_glyph(ui, r.center(), glyph::WARNING, 14.0, t.warn);
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(format!("Needs {}", missing.join(" and ")))
                        .font(FontId::new(t.label(), fonts::semibold())),
                );
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "rclone talks to the server; WinFsp lets it appear as a drive. Both are free and open source. WinFsp asks for administrator permission.",
                        )
                        .size(t.small())
                        .color(t.muted),
                    )
                    .wrap(),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| match progress {
                    Some(progress) => {
                        ui.add(egui::Spinner::new().size(14.0).color(t.accent));
                        ui.label(
                            RichText::new(progress)
                                .size(t.small())
                                .color(t.muted),
                        );
                    }
                    None => {
                        ui.add_enabled_ui(enabled, |ui| {
                            if primary_button(ui, t, glyph::DOWNLOAD, "Install with winget").clicked() {
                                clicked = true;
                            }
                        });
                    }
                });
            });
        });
    });
    clicked
}

/// The seven providers as tiles; returns the clicked one.
fn provider_tiles(ui: &mut Ui, t: &Theme) -> Option<Kind> {
    let mut chosen = None;
    let gap = 10.0;
    let w = (ui.available_width() - gap) / 2.0;
    for row in Kind::ALL.chunks(2) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &k in row {
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 62.0), Sense::click());
                let fill = if resp.hovered() {
                    t.hover
                } else {
                    crate::ui::widgets::field_fill(t)
                };
                let radius = t.round(9.0, rect.height());
                theme::gloss_fill(ui.painter(), rect, radius, fill, t);
                ui.painter().rect_stroke(
                    rect,
                    radius,
                    Stroke::new(1.0, if resp.hovered() { t.accent } else { t.line }),
                    egui::StrokeKind::Inside,
                );
                let icon = Rect::from_center_size(
                    Pos2::new(rect.left() + 30.0, rect.center().y),
                    Vec2::splat(36.0),
                );
                ui.painter().rect_filled(icon, 9, t.accent_soft);
                theme::paint_glyph(ui, icon.center(), kind_glyph(k), 17.0, t.accent);
                let x = rect.left() + 58.0;
                ui.painter().text(
                    Pos2::new(x, rect.center().y - 9.0),
                    egui::Align2::LEFT_CENTER,
                    k.label(),
                    FontId::new(t.label(), fonts::semibold()),
                    t.text,
                );
                ui.painter().text(
                    Pos2::new(x, rect.center().y + 10.0),
                    egui::Align2::LEFT_CENTER,
                    k.blurb(),
                    FontId::proportional(t.small()),
                    t.muted,
                );
                if resp
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
                {
                    chosen = Some(k);
                }
            }
        });
        ui.add_space(gap - ui.spacing().item_spacing.y);
    }
    chosen
}

fn label_cell(ui: &mut Ui, t: &Theme, text: &str) {
    ui.add_sized(
        Vec2::new(130.0, 34.0),
        egui::Label::new(RichText::new(text).color(t.muted)),
    );
}

fn form(ui: &mut Ui, t: &Theme, d: &mut CloudDialog) {
    let editing = d.edit.is_some();
    egui::Grid::new("cloud-form")
        .num_columns(2)
        .spacing([10.0, 8.0])
        .show(ui, |ui| {
            label_cell(ui, t, "Name");
            let r = field(
                ui,
                t,
                "cloud-name",
                &mut d.name,
                "Shown in the sidebar",
                None,
                FIELD_W,
            );
            if d.focus > 0 {
                r.request_focus();
                d.focus -= 1;
            }
            ui.end_row();
            for f in d.kind.fields() {
                label_cell(ui, t, f.label);
                let v = d.values.entry(f.key.to_owned()).or_default();
                let key = format!("cloud-{}", f.key);
                match f.kind {
                    FieldKind::Text => {
                        field(ui, t, &key, v, f.hint, None, FIELD_W);
                    }
                    FieldKind::Port => {
                        field(ui, t, &key, v, f.hint, None, 90.0);
                    }
                    FieldKind::Secret => {
                        let hint = if editing {
                            "Unchanged (type to replace)"
                        } else {
                            f.hint
                        };
                        secret_field(ui, t, &key, v, hint, FIELD_W);
                    }
                    FieldKind::Choice(options) => {
                        let shown = options
                            .iter()
                            .find(|(k, _)| k == v)
                            .map_or(v.as_str(), |(_, l)| *l)
                            .to_owned();
                        egui::ComboBox::from_id_salt(&key)
                            .selected_text(shown)
                            .width(FIELD_W - 8.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in options.iter() {
                                    ui.selectable_value(v, (*k).to_owned(), *l);
                                }
                            });
                    }
                    FieldKind::Check => {
                        let mut on = v == "true";
                        ui.horizontal(|ui| {
                            ui.set_min_height(34.0);
                            if switch(ui, t, &mut on).changed() || on != (v == "true") {
                                *v = on.to_string();
                            }
                        });
                    }
                }
                ui.end_row();
            }
            let (root_label, root_hint) = d.kind.root_label();
            label_cell(ui, t, root_label);
            field(ui, t, "cloud-root", &mut d.root, root_hint, None, FIELD_W);
            ui.end_row();
            label_cell(ui, t, "Drive letter");
            let shown = d
                .letter
                .map_or("Automatic (first free)".to_owned(), |l| format!("{l}:"));
            egui::ComboBox::from_id_salt("cloud-letter")
                .selected_text(shown)
                .width(FIELD_W - 8.0)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.letter, None, "Automatic (first free)");
                    for &l in &d.letters {
                        ui.selectable_value(&mut d.letter, Some(l), format!("{l}:"));
                    }
                });
            ui.end_row();
        });
    ui.add_space(8.0);
    let row = |ui: &mut Ui, on: &mut bool, label: &str, sub: &str| {
        ui.horizontal(|ui| {
            switch(ui, t, on);
            ui.add_space(6.0);
            ui.label(label);
            ui.label(RichText::new(sub).size(t.small()).color(t.faint));
        });
        ui.add_space(4.0);
    };
    row(ui, &mut d.automount, "Connect when the app starts", "");
    row(
        ui,
        &mut d.read_only,
        "Read-only",
        "Files can't be changed through this drive",
    );
    if d.kind.oauth() {
        if editing {
            row(
                ui,
                &mut d.sign_in,
                "Sign in again",
                "Use another account or fix an expired sign-in",
            );
        }
        if !editing || d.sign_in {
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "Your browser opens so you can sign in to {}. The sign-in is kept encrypted; the key is in Windows Credential Manager.",
                        d.kind.label()
                    ))
                    .size(t.small())
                    .color(t.muted),
                )
                .wrap(),
            );
        }
    } else {
        ui.add_space(4.0);
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Passwords are kept encrypted; the key is in Windows Credential Manager.",
                )
                .size(t.small())
                .color(t.muted),
            )
            .wrap(),
        );
    }
}
