//! Cloud connections UI: the sidebar CLOUD section, the add/edit dialog (provider tiles, then a
//! form), the rclone/WinFsp install banner and the remove confirmation.

use eframe::egui::{
    self, Color32, FontId, Id, Modal, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

use crate::{
    cloud::{self, Change, FieldKind, Kind, Status},
    fonts,
    theme::{self, Theme, glyph},
    ui::widgets::{field, ghost_button, primary_button, secret_field, switch},
};

use super::state::*;
pub(crate) use super::state::{CloudAction, CloudState};

pub(super) mod recovery;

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
        Status::On(root) => format!("Connected at {}", cloud::root_label(root)),
        Status::Error(e) => e.clone(),
    }
}

pub(super) fn section(
    ui: &mut Ui,
    cloud: &CloudState,
    current: Option<&std::path::PathBuf>,
) -> Option<CloudAction> {
    let t = Theme::get(ui.ctx());
    let mut action = None;
    if let Some(error) = &cloud.load_error {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::REFRESH,
                "Retry cloud connections",
            ))
            .clicked()
        {
            action = Some(CloudAction::Reload);
        }
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::FOLDER_OPEN,
                "Show settings folder",
            ))
            .clicked()
        {
            action = Some(CloudAction::ShowSettings);
        }
        if cloud.confirm_start_over {
            ui.label(RichText::new(
                "Start with no cloud connections? The unreadable file is kept as a copy in the settings folder; rclone's settings and your files in the cloud aren't touched."
            ).color(t.warn));
            ui.horizontal(|ui| {
                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::UNDO, "Start over")).clicked() {
                    action = Some(CloudAction::StartOver);
                }
                if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CLOSE, "Cancel")).clicked() {
                    action = Some(CloudAction::CancelStartOver);
                }
            });
        } else if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::UNDO, "Start over…")).on_hover_text(
            "If Retry keeps failing: keep a copy of the unreadable file and start with no cloud connections."
        ).clicked() {
            action = Some(CloudAction::AskStartOver);
        }
        return action;
    }
    if let Some(error) = cloud.discovery.error() {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::REFRESH,
                "Recheck cloud prerequisites",
            ))
            .clicked()
        {
            action = Some(CloudAction::RecheckTools);
        }
    }
    if !cloud.connections_enabled() {
        ui.add(
            egui::Label::new(
                RichText::new(
                    "Cloud connections are disabled. Existing mounted drives remain available.",
                )
                .color(t.warn),
            )
            .wrap(),
        );
    }
    if let Some(warning) = cloud
        .metadata
        .as_ref()
        .and_then(cloud::Metadata::recovery_warning)
    {
        // One line in the narrow sidebar; egui shows the whole text on hover.
        ui.add(
            egui::Label::new(RichText::new(warning).color(t.warn))
                .truncate()
                .show_tooltip_when_elided(false),
        )
        .on_hover_text(warning);
    }
    if let Some(progress) = cloud.configuration_progress() {
        ui.horizontal_wrapped(|ui| {
            ui.spinner();
            ui.label(progress);
        });
    }
    if let Some(error) = cloud.configuration_error() {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
    }
    if let Some(record) = cloud.pending_change()
        && !cloud.configuration_running()
    {
        let name = &record.change.connection().name;
        ui.add(egui::Label::new(RichText::new(format!("{name}: last change unconfirmed")).color(t.warn)).truncate().show_tooltip_when_elided(false))
            .on_hover_text(format!(
                "Lucis Rover couldn't confirm whether your last change to {name} finished. Cloud drives won't connect automatically, and connections can't be added, until this is sorted out."
            ));
        if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Check again")).on_hover_text(
            "Looks at rclone's saved settings without changing anything. If a new connection left nothing behind, the change is cleared."
        ).clicked() {
            action = Some(CloudAction::Recheck);
        }
        if matches!(record.receipt, Some(cloud::Receipt::Saved | cloud::Receipt::Deleted | cloud::Receipt::Unchanged))
            && cloud.recovery_path().is_none()
            && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CHECK, "Use the known result")).on_hover_text(
                "The change is known to have finished: check rclone's settings once more and record it here. Drives stay disconnected until you connect them."
            ).clicked()
        {
            action = Some(CloudAction::ResolveKnown);
        }
    }
    if let Some(message) = cloud.reconciliation_message() {
        ui.add(
            egui::Label::new(RichText::new(message).color(t.muted))
                .truncate()
                .show_tooltip_when_elided(false),
        )
        .on_hover_text(message);
    }
    if let Some(error) = &cloud.persistence_error {
        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::REFRESH,
                "Retry saving cloud connections",
            ))
            .clicked()
        {
            action = Some(CloudAction::RetrySave);
        }
        if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::SAVE, "Save a copy of the changes")).on_hover_text(
            "Saves the unsaved cloud settings in a separate file next to cloud.json, without replacing it. You still choose which settings to keep afterwards."
        ).clicked() {
            action = Some(CloudAction::RecoverSave);
        }
    }
    if let Some(path) = cloud.recovery_path() {
        ui.add(egui::Label::new(RichText::new("Two versions of cloud settings").color(t.warn)).truncate().show_tooltip_when_elided(false))
            .on_hover_text("Two versions of the cloud settings exist. Choose which to keep; until then, cloud drives won't connect automatically and connections can't be changed.");
        if ui
            .add(crate::ui::widgets::icon_text(
                crate::theme::glyph::FOLDER_OPEN,
                "Show recovery folder",
            ))
            .on_hover_text(path.display().to_string())
            .clicked()
        {
            action = Some(CloudAction::ShowRecovery);
        }
    }
    if (cloud.recovery_path().is_some()
        || cloud.pending_change().is_some()
        || cloud.persistence_pending())
        && !cloud.configuration_running()
        && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::SHIELD, if cloud.recovery_path().is_some() || cloud.persistence_pending() {
            "Choose which settings to keep…"
        } else {
            "Sort out this change…"
        })).on_hover_text(
            "Opens a window to choose which cloud settings to keep, or to remove the connection whose change didn't finish from Lucis Rover. Copies of every version are kept, and nothing in rclone or in the cloud is changed."
        ).clicked()
    {
        action = Some(CloudAction::ReviewRecovery);
    }
    if cloud.conns.is_empty() {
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
                "SFTP, FTP, WebDAV, S3, Google Drive, OneDrive or Dropbox as a folder or drive",
            )
            .clicked()
        {
            action = Some(CloudAction::Add);
        }
        return action;
    }
    for c in &cloud.conns {
        let st = cloud.status(&c.id);
        let badge = match &st {
            Status::On(root)
                if cloud::letter_of(root).is_some() && root.components().count() <= 2 =>
            {
                Some(cloud::root_label(root))
            }
            Status::Connecting | Status::Disconnecting | Status::Draining { .. } => {
                Some("…".to_owned())
            }
            _ => None,
        };
        let active =
            matches!(&st, Status::On(root) if current.is_some_and(|p| cloud::is_under(p, root)));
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
            Status::Connecting | Status::Disconnecting | Status::Draining { .. } => Some(t.warn),
            Status::Error(_) => Some(t.danger),
            Status::Off => None,
        };
        if let Some(color) = dot {
            let at = Pos2::new(resp.rect.left() + 35.0, resp.rect.center().y + 5.0);
            ui.painter().circle_filled(at, 3.5, color);
            ui.painter()
                .circle_stroke(at, 3.5, Stroke::new(1.0, t.surface));
        }
        if resp.clicked()
            && (cloud.connections_enabled() || matches!(st, Status::On(_)))
            && !matches!(st, Status::Disconnecting | Status::Draining { .. })
        {
            action = Some(match st {
                Status::On(_) => CloudAction::Open(c.id.clone()),
                _ => CloudAction::Connect(c.id.clone()),
            });
        }
        resp.on_hover_text(format!("{}\n{}", c.summary(), status_text(&st)))
            .context_menu(|ui| {
                if cloud.mounts.can_force(&c.id)
                    && ui
                        .button(theme::mi("Force disconnect"))
                        .on_hover_text(FORCE_HINT)
                        .clicked()
                {
                    action = Some(CloudAction::ForceDisconnect(c.id.clone()));
                }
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
                        ui.add_enabled(false, crate::ui::widgets::icon_text(crate::theme::glyph::DISCONNECT, "Disconnecting…"));
                    }
                    Status::Draining { .. } => {
                        ui.add_enabled(false, crate::ui::widgets::icon_text(crate::theme::glyph::SYNC, "Waiting for cached uploads…"));
                    }
                    Status::Error(_) if cloud.mounts.retained(&c.id) => {
                        if ui.button(theme::mi("Retry disconnect")).clicked() {
                            action = Some(CloudAction::Disconnect(c.id.clone()));
                        }
                        if ui.button(theme::mi("Disconnect anyway")).on_hover_text(
                            "Waits for uploads to finish, then stops the drive. Save and close files open on this drive first: a program still writing to it would lose those changes."
                        ).clicked() {
                            action = Some(CloudAction::DisconnectAnyway(c.id.clone()));
                        }
                    }
                    _ => {
                        if ui
                            .add_enabled(
                                cloud.connections_enabled(),
                                egui::Button::new(theme::mi("Connect")),
                            )
                            .clicked()
                        {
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

pub(crate) const FORCE_HINT: &str = "Ends the drive now. Files that haven't uploaded stay in the cache and upload the next time it connects; a program still writing to the drive loses unsaved changes.";

pub(super) enum RemoveAction {
    Remove,
    Cancel,
}

pub(super) fn remove_dialog(ctx: &egui::Context, name: &str) -> Option<RemoveAction> {
    let t = Theme::get(ctx);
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
            if ghost_button(ui, &t, Some(crate::theme::glyph::CLOSE), "Cancel", false).clicked() {
                no = true;
            }
            ui.add_space(6.0);
            if primary_button(ui, &t, glyph::DELETE, "Remove").clicked() {
                yes = true;
            }
        });
    });

    if yes {
        Some(RemoveAction::Remove)
    } else if no || r.should_close() {
        Some(RemoveAction::Cancel)
    } else {
        None
    }
}

pub(super) struct DialogEnv<'a> {
    pub(super) tools: cloud::Tools,
    pub(super) installing: bool,
    pub(super) install_progress: Option<String>,
    pub(super) install_result: Option<Result<String, String>>,
    pub(super) requests_blocked: bool,
    pub(super) taken: Vec<String>,
    pub(super) busy: bool,
    pub(super) progress: Option<String>,
    pub(super) discovery_error: Option<&'a str>,
}

pub(super) struct DialogOutcome {
    pub(super) save: bool,
    pub(super) close: bool,
    pub(super) install: bool,
    pub(super) cancel_steps: bool,
}

pub(super) fn dialog(
    ctx: &egui::Context,
    d: &mut CloudDialog,
    env: DialogEnv<'_>,
) -> DialogOutcome {
    let t = Theme::get(ctx);
    let DialogEnv {
        tools,
        installing,
        install_progress,
        install_result,
        requests_blocked,
        taken,
        busy,
        progress,
        discovery_error,
    } = env;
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
                "It shows up as a folder or a drive letter, in this app and in every other program.",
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
                !requests_blocked && !busy && !installing,
            );
        }
        if let Some(result) = &install_result {
            let (message, color) = match result {
                Ok(message) => (message, t.muted),
                Err(error) => (error, t.danger),
            };
            ui.add(egui::Label::new(RichText::new(message).color(color)).wrap());
        }
        if let Some(error) = discovery_error {
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
        }
        if d.picking && let Some(error) = &d.error {
            crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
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
                if ghost_button(ui, &t, Some(crate::theme::glyph::CLOSE), "Cancel", false).clicked() {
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
                    // Stacked, so Details opens full width under the message, not in a column.
                    ui.vertical(|ui| crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e));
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
                crate::ui::widgets::busy_ring(ui, 16.0);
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
                    if ghost_button(ui, &t, Some(crate::theme::glyph::CLOSE), "Cancel remaining steps", false)
                        .on_hover_text("Started configuration writes must finish. Cancelling remaining reads does not delete saved configuration.")
                        .clicked()
                    {
                        cancel_steps = true;
                    }
                    return;
                }
                if ghost_button(ui, &t, Some(crate::theme::glyph::CLOSE), "Cancel", false).clicked() {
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

    DialogOutcome {
        save,
        close: close || r.should_close(),
        install,
        cancel_steps,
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
                        crate::ui::widgets::busy_ring(ui, 14.0);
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
            label_cell(ui, t, "Show it as");
            ui.horizontal(|ui| {
                ui.set_min_height(34.0);
                ui.radio_value(&mut d.use_folder, true, "A folder");
                ui.add_space(8.0);
                ui.radio_value(&mut d.use_folder, false, "A drive letter");
            });
            ui.end_row();
            if d.use_folder {
                label_cell(ui, t, "Local folder");
                let hint = cloud::default_folder(&d.name)
                    .map_or_else(String::new, |f| f.display().to_string());
                field(ui, t, "cloud-folder", &mut d.folder, &hint, None, FIELD_W);
                ui.end_row();
                ui.label("");
                ui.label(
                    RichText::new("A new or empty folder. Files download when they're opened.")
                        .size(t.small())
                        .color(t.faint),
                );
                ui.end_row();
                return;
            }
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
