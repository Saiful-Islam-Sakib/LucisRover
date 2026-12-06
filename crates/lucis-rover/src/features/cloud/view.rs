//! Cloud connections UI: the sidebar CLOUD section, the add/edit dialog (provider tiles, then a
//! form), the rclone/WinFsp install banner and the remove confirmation.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, atomic::Ordering},
};

use eframe::egui::{
    self, Color32, FontId, Id, Modal, Pos2, Rect, RichText, Sense, Stroke, Ui, Vec2,
};

use crate::{
    app::App,
    cloud::{self, Cloud, Conn, FieldKind, Kind, Status, Task},
    fonts,
    theme::{self, Theme, glyph},
    ui::widgets::{field, ghost_button, primary_button, secret_field, switch},
};

const GREEN: Color32 = Color32::from_rgb(52, 199, 89);
const FIELD_W: f32 = 330.0;

pub(crate) struct CloudState {
    pub svc: Cloud,
    pub conns: Vec<Conn>,
    pub dialog: Option<CloudDialog>,
    /// Id of the connection waiting for "Remove?" confirmation.
    pub remove: Option<String>,
    pub install: Option<Arc<Task>>,
    pub install_error: Option<String>,
    /// Open this connection's drive in a side once it's connected.
    open_when_ready: Option<(usize, String)>,
    /// Last seen statuses, to notice drives coming and going.
    seen: HashMap<String, Status>,
}

impl CloudState {
    pub fn new(ctx: &egui::Context) -> Self {
        let c = ctx.clone();
        Self {
            svc: Cloud::new(Arc::new(move || c.request_repaint())),
            conns: cloud::load(),
            dialog: None,
            remove: None,
            install: None,
            install_error: None,
            open_when_ready: None,
            seen: HashMap::new(),
        }
    }

    pub fn modal_open(&self) -> bool {
        self.dialog.is_some() || self.remove.is_some()
    }

    fn get(&self, id: &str) -> Option<&Conn> {
        self.conns.iter().find(|c| c.id == id)
    }
}

pub(crate) struct CloudDialog {
    picking: bool,
    kind: Kind,
    edit: Option<String>,
    name: String,
    values: BTreeMap<String, String>,
    root: String,
    letter: Option<char>,
    letters: Vec<char>,
    automount: bool,
    read_only: bool,
    sign_in: bool,
    task: Option<Arc<Task>>,
    pending: Option<Conn>,
    error: Option<String>,
    /// The error has been scrolled into view once.
    error_shown: bool,
    focus: u8,
}

pub(crate) enum CloudAction {
    Open(String),
    Connect(String),
    Disconnect(String),
    Edit(String),
    Remove(String),
    Add,
}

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
        Status::On(l) => format!("Connected as {l}:"),
        Status::Error(e) => e.clone(),
    }
}

impl App {
    /// Detects rclone/WinFsp and reconnects "connect at startup" drives.
    pub(crate) fn cloud_start(&self) {
        self.cloud.svc.start(self.cloud.conns.clone());
    }

    fn cloud_save(&mut self) {
        if let Err(e) = cloud::save(&self.cloud.conns) {
            self.notify(format!("Couldn't save cloud connections: {e}"));
        }
    }

    /// Per frame: opens drives that just connected and refreshes the drive list when a cloud
    /// drive comes or goes.
    pub(crate) fn cloud_tick(&mut self) {
        let mut changed = false;
        let mut failed = Vec::new();
        for c in &self.cloud.conns {
            let s = self.cloud.svc.status(&c.id);
            let before = self.cloud.seen.get(&c.id);
            if before != Some(&s) {
                let was_on = matches!(before, Some(Status::On(_)));
                if was_on != matches!(s, Status::On(_)) {
                    changed = true;
                }
                if let Status::Error(e) = &s {
                    failed.push((c.id.clone(), c.name.clone(), e.clone()));
                }
                self.cloud.seen.insert(c.id.clone(), s);
            }
        }
        if changed {
            self.load_places();
        }
        if let Some((side, id)) = self.cloud.open_when_ready.clone() {
            match self.cloud.svc.status(&id) {
                Status::On(l) => {
                    self.cloud.open_when_ready = None;
                    self.navigate(side, cloud::drive_root(l));
                }
                Status::Error(_) | Status::Off => self.cloud.open_when_ready = None,
                Status::Connecting => {}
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
        if self.cloud.conns.is_empty() {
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
        for c in &self.cloud.conns {
            let st = self.cloud.svc.status(&c.id);
            let badge = match &st {
                Status::On(l) => Some(format!("{l}:")),
                Status::Connecting => Some("…".to_owned()),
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
                Status::Connecting => Some(t.warn),
                Status::Error(_) => Some(t.danger),
                Status::Off => None,
            };
            if let Some(color) = dot {
                let at = Pos2::new(resp.rect.left() + 35.0, resp.rect.center().y + 5.0);
                ui.painter().circle_filled(at, 3.5, color);
                ui.painter()
                    .circle_stroke(at, 3.5, Stroke::new(1.0, t.surface));
            }
            if resp.clicked() {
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
        let s = self.active;
        match a {
            CloudAction::Open(id) => {
                if let Status::On(l) = self.cloud.svc.status(&id) {
                    self.navigate(s, cloud::drive_root(l));
                }
            }
            CloudAction::Connect(id) => {
                let Some(c) = self.cloud.get(&id).cloned() else {
                    return;
                };
                if !self.cloud.svc.tools().ready() {
                    // The dialog shows what's missing and offers to install it.
                    self.open_cloud_dialog(Some(&id));
                    return;
                }
                self.cloud.open_when_ready = Some((s, id));
                self.cloud.svc.connect(c);
            }
            CloudAction::Disconnect(id) => {
                if self
                    .cloud
                    .open_when_ready
                    .as_ref()
                    .is_some_and(|(_, w)| *w == id)
                {
                    self.cloud.open_when_ready = None;
                }
                self.cloud.svc.disconnect(&id);
            }
            CloudAction::Edit(id) => self.open_cloud_dialog(Some(&id)),
            CloudAction::Remove(id) => self.cloud.remove = Some(id),
            CloudAction::Add => self.open_cloud_dialog(None),
        }
    }

    pub(crate) fn open_cloud_dialog(&mut self, edit: Option<&str>) {
        self.cloud.svc.refresh_tools();
        let conn = edit.and_then(|id| self.cloud.get(id)).cloned();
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
                task: None,
                pending: None,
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
                task: None,
                pending: None,
                error: None,
                error_shown: false,
                focus: 0,
            },
        };
        self.cloud.dialog = Some(d);
    }

    pub(crate) fn cloud_dialogs(&mut self, ctx: &egui::Context) {
        self.cloud_finish_save();
        if self.cloud.remove.is_some() {
            self.cloud_remove_dialog(ctx);
        } else if self.cloud.dialog.is_some() {
            self.cloud_dialog(ctx);
        }
    }

    /// Applies a finished save: keeps the connection, closes the dialog and connects.
    fn cloud_finish_save(&mut self) {
        let Some(d) = &mut self.cloud.dialog else {
            return;
        };
        let Some(r) = d.task.as_ref().and_then(|t| t.result()) else {
            return;
        };
        d.task = None;
        if let Err(e) = r {
            d.error = Some(e);
            d.pending = None;
            return;
        }
        let Some(conn) = d.pending.take() else {
            return;
        };
        self.cloud.dialog = None;
        let was_on = !matches!(
            self.cloud.svc.status(&conn.id),
            Status::Off | Status::Error(_)
        );
        match self.cloud.conns.iter_mut().find(|c| c.id == conn.id) {
            Some(c) => *c = conn.clone(),
            None => self.cloud.conns.push(conn.clone()),
        }
        self.cloud_save();
        if was_on {
            self.cloud.svc.disconnect(&conn.id);
        }
        if self.cloud.svc.tools().ready() {
            self.cloud.open_when_ready = Some((self.active, conn.id.clone()));
            self.cloud.svc.connect(conn);
        } else {
            self.notify(format!(
                "Saved {}. Install WinFsp to show it as a drive.",
                conn.name
            ));
        }
    }

    fn cloud_remove_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let Some(id) = self.cloud.remove.clone() else {
            return;
        };
        let name = self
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
                    "Its drive is disconnected and its saved sign-in is deleted. Files on the server aren't touched.",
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
            self.cloud.svc.remove(&id);
            self.cloud.conns.retain(|c| c.id != id);
            self.cloud.seen.remove(&id);
            self.cloud_save();
            self.cloud.remove = None;
        } else if no || r.should_close() {
            self.cloud.remove = None;
        }
    }

    fn cloud_dialog(&mut self, ctx: &egui::Context) {
        let t = Theme::get(ctx);
        let tools = self.cloud.svc.tools();
        let installing = self.cloud.install.clone();
        if let Some(task) = &installing
            && let Some(r) = task.result()
        {
            self.cloud.install = None;
            self.cloud.install_error = r.err();
        }
        let install_error = self.cloud.install_error.clone();
        let taken: Vec<String> = self.cloud.conns.iter().map(|c| c.name.clone()).collect();
        let Some(d) = &mut self.cloud.dialog else {
            return;
        };
        let busy = d.task.is_some();
        let (mut save, mut close, mut install) = (false, false, false);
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
                    installing.as_deref(),
                    install_error.as_deref(),
                );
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
            let scroll_to_error = d.error.is_some() && d.task.is_none() && !d.error_shown;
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
                    let msg = d
                        .task
                        .as_ref()
                        .map(|t| t.progress.lock().unwrap().clone())
                        .unwrap_or_default();
                    ui.add(egui::Label::new(RichText::new(msg).color(t.muted)).wrap());
                } else if d.edit.is_none()
                    && ghost_button(ui, &t, Some(glyph::BACK), "Back", false).clicked()
                {
                    d.picking = true;
                    d.error = None;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if busy {
                        if ghost_button(ui, &t, None, "Cancel", false).clicked()
                            && let Some(task) = &d.task
                        {
                            task.cancel.store(true, Ordering::Relaxed);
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
                    if primary_button(ui, &t, glyph::CHECK, label).clicked() {
                        save = true;
                    }
                });
            });
        });
        if install && installing.is_none() {
            self.cloud.install_error = None;
            self.cloud.install = Some(self.cloud.svc.install(tools.missing()));
        }
        let Some(d) = &mut self.cloud.dialog else {
            return;
        };
        if (close || r.should_close()) && d.task.is_none() {
            self.cloud.dialog = None;
            return;
        }
        if save
            || (!d.picking
                && d.task.is_none()
                && ctx.input(|i| i.key_pressed(egui::Key::Enter))
                && !ctx.memory(|m| m.focused().is_some()))
        {
            self.cloud_submit();
        }
    }

    fn cloud_submit(&mut self) {
        let tools = self.cloud.svc.tools();
        let ids: Vec<Conn> = self.cloud.conns.clone();
        let Some(d) = &mut self.cloud.dialog else {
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
        let conn = Conn {
            id: d.edit.clone().unwrap_or_else(|| cloud::new_id(&ids)),
            name,
            kind: d.kind,
            values,
            root: d.root.trim().to_owned(),
            letter: d.letter,
            automount: d.automount,
            read_only: d.read_only,
        };
        d.error = None;
        d.task = Some(
            self.cloud
                .svc
                .save(conn.clone(), secrets, !editing, d.sign_in),
        );
        d.pending = Some(conn);
    }
}

fn unique_name(base: &str, taken: &[String]) -> String {
    let base = base.split(" / ").next().unwrap_or(base).to_owned();
    if !taken.iter().any(|n| n.eq_ignore_ascii_case(&base)) {
        return base;
    }
    (2..)
        .map(|i| format!("{base} {i}"))
        .find(|n| !taken.iter().any(|t| t.eq_ignore_ascii_case(n)))
        .unwrap_or(base)
}

/// "Needs rclone and WinFsp" with an Install button. Returns true when Install was clicked.
fn prereq_banner(
    ui: &mut Ui,
    t: &Theme,
    tools: &cloud::Tools,
    installing: Option<&Task>,
    error: Option<&str>,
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
                if let Some(e) = error {
                    ui.label(RichText::new(e).size(t.small()).color(t.danger));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| match installing {
                    Some(task) => {
                        ui.add(egui::Spinner::new().size(14.0).color(t.accent));
                        ui.label(
                            RichText::new(task.progress.lock().unwrap().clone())
                                .size(t.small())
                                .color(t.muted),
                        );
                    }
                    None => {
                        if primary_button(ui, t, glyph::DOWNLOAD, "Install with winget").clicked() {
                            clicked = true;
                        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unique_names() {
        let taken = vec!["SFTP".to_owned(), "SFTP 2".to_owned()];
        assert_eq!(unique_name("SFTP / SSH", &taken), "SFTP 3");
        assert_eq!(unique_name("Dropbox", &taken), "Dropbox");
    }
}
