//! Storage dashboard (disks, partition bars, volumes, drive aliases), device-change refresh,
//! and safe eject.

use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use lucis_rover_core::format::format_size;
use lucis_rover_storage::{
    BusKind, Disk, DriveType, Health, MappingKind, MediaKind, Partition, PartitionStyle, Segment,
    Snapshot, Volume,
    helper::{HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest},
};
use serde::{Deserialize, Serialize};

use crate::app::{App, Msg};

/// Device-arrival broadcasts come in bursts; wait for them to settle before rescanning.
const DEVICE_SETTLE: Duration = Duration::from_millis(700);

#[derive(Default)]
pub(crate) struct Storage {
    pub snap: Option<Snapshot>,
    loading: bool,
    rescan_pending: bool,
    pub open: bool,
    /// Drive letters with an eject in progress.
    ejecting: Vec<char>,
    wsl_loading: bool,
    wsl_distros: Vec<String>,
    wsl_error: Option<String>,
    selected_distro: Option<String>,
    linux_busy: Vec<(u32, u32)>,
    linux_mounts: Vec<LinuxMount>,
    rescan_at: Option<Instant>,
    selected: Option<(u32, usize)>,
    dialog: Option<StorageDialog>,
    /// Disk management is switched on (mirrors `settings.disk_management`).
    manage: bool,
    disk_op: Option<crate::diskmgmt_ui::DiskOp>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LinuxMount {
    disk_number: u32,
    disk_size: u64,
    disk_serial: String,
    partition_number: u32,
    distro: String,
    #[serde(default)]
    writable: bool,
}

enum Action {
    Open(PathBuf),
    Eject(char),
    Rescan,
    Select(u32, usize),
    /// Open the drive-health window: disk number and title.
    Health(u32, String),
    DiskOp(crate::diskmgmt_ui::DiskOpKind),
    AddMountPoint(String),
    RemoveMountPoint(String),
    /// The last field: read-write.
    MountLinux(Disk, Partition, String, bool),
    RemountLinux(Disk, Partition, String, bool),
    UnmountLinux(Disk, Partition, String),
    /// Ask before mounting (or switching) read-write; the last field: already mounted.
    ConfirmWritable(Disk, Partition, String, bool),
}

#[derive(Clone)]
enum StorageDialog {
    AddMountPoint {
        volume: String,
        letter: char,
        folder: String,
        use_folder: bool,
    },
    RemoveMountPoint(String),
    LinuxWritable {
        disk: Box<Disk>,
        partition: Box<Partition>,
        distro: String,
        remount: bool,
    },
}

/// How the sidebar should present a drive letter.
pub(crate) struct DriveLook {
    pub icon: &'static str,
    /// `subst` target, shown instead of a capacity bar (it's the target volume's capacity).
    pub alias_of: Option<String>,
    pub network: Option<String>,
    pub ejectable: bool,
    pub ejecting: bool,
    pub detail: Option<String>,
}

fn color_for(snap: &Snapshot, disk: &Disk, part: &Partition) -> Color32 {
    let linux = part.ptype.is_linux() || part.probed.as_ref().is_some_and(|f| f.kind.is_linux());
    if linux {
        Color32::from_rgb(222, 132, 44)
    } else if part.ptype.is_system() {
        Color32::from_rgb(112, 116, 128)
    } else if snap.volume_of(disk, part).is_some_and(|v| v.fs.is_some()) {
        Color32::from_rgb(66, 125, 214)
    } else {
        Color32::from_rgb(140, 96, 190)
    }
}

const FREE_COLOR: Color32 = Color32::from_rgb(70, 74, 80);

fn health_text(h: Health) -> (&'static str, Color32) {
    match h {
        Health::Healthy => ("● Healthy", Color32::from_rgb(80, 180, 90)),
        Health::Warning => ("▲ Warning", Color32::from_rgb(230, 170, 40)),
        Health::Unhealthy => ("✖ Failing — back up now", Color32::from_rgb(220, 70, 60)),
        Health::Unknown => ("", Color32::GRAY),
    }
}

fn disk_icon(d: &Disk) -> &'static str {
    match d.bus {
        BusKind::Usb => "🔌",
        BusKind::FileBacked | BusKind::Virtual => "📀",
        BusKind::Sd | BusKind::Mmc => "💳",
        _ => "💾",
    }
}

fn ejectable_disk(d: &Disk) -> bool {
    d.removable
        || matches!(
            d.bus,
            BusKind::Usb | BusKind::FileBacked | BusKind::Sd | BusKind::Mmc
        )
}

fn volume_name(v: &Volume) -> String {
    let label = if v.label.is_empty() {
        "Volume"
    } else {
        v.label.as_str()
    };
    match v.letter() {
        Some(l) => format!("{l}: {label}"),
        None => label.to_string(),
    }
}

fn status(snap: &Snapshot, disk: &Disk, part: &Partition, vol: Option<&Volume>) -> String {
    let linux = part.ptype.is_linux() || part.probed.as_ref().is_some_and(|f| f.kind.is_linux());
    match vol {
        _ if linux => "Linux — Windows can't open it directly".into(),
        Some(v) if v.fs.is_none() => "Unformatted or unrecognized".into(),
        Some(v) if v.mount_points.is_empty() && part.ptype.is_system() => "System (hidden)".into(),
        Some(v) if v.mount_points.is_empty() => "No drive letter".into(),
        Some(v) => {
            let mut s = v.mount_points.join("  ");
            if let Some(letter) = v.letter()
                && snap
                    .volumes
                    .iter()
                    .any(|o| o.path != v.path && o.letter() == Some(letter))
            {
                s.push_str(" (duplicate)");
            }
            s
        }
        None if part.ptype.is_system() => "System (hidden)".into(),
        None if disk.style == PartitionStyle::Raw => "Not initialized".into(),
        None => "Not mounted".into(),
    }
}

impl App {
    pub(crate) fn restore_linux_mounts(&mut self) -> Result<(), String> {
        let Some(contents) = crate::session::Session::read_config("linux-mounts.json") else {
            return Ok(());
        };
        self.storage.linux_mounts = serde_json::from_str(&contents)
            .map_err(|error| format!("Couldn't read saved Linux mount state: {error}"))?;
        Ok(())
    }

    fn save_linux_mounts(&self) -> Result<(), String> {
        let saved: Vec<_> = self
            .storage
            .linux_mounts
            .iter()
            .filter(|mount| !mount.disk_serial.is_empty())
            .cloned()
            .collect();
        let json = serde_json::to_string_pretty(&saved)
            .map_err(|error| format!("Couldn't serialize Linux mount state: {error}"))?;
        crate::session::Session::write_config("linux-mounts.json", &json)
            .map_err(|error| format!("Couldn't save Linux mount state: {error}"))
    }

    pub(crate) fn load_storage(&mut self) {
        if self.storage.loading {
            return;
        }
        self.storage.loading = true;
        self.storage.wsl_loading = true;
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let snap = crate::winstorage::snapshot();
            if tx.send(Msg::Storage(Box::new(snap))).is_ok() {
                ctx.request_repaint();
            }
            if tx
                .send(Msg::WslDistros(crate::wsl::distributions()))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn wsl_distros_loaded(&mut self, result: Result<Vec<String>, String>) {
        self.storage.wsl_loading = false;
        match result {
            Ok(distros) => {
                if self
                    .storage
                    .selected_distro
                    .as_ref()
                    .is_none_or(|selected| !distros.contains(selected))
                {
                    self.storage.selected_distro = distros.first().cloned();
                }
                self.storage.wsl_error = None;
                self.storage.wsl_distros = distros;
            }
            Err(error) => {
                self.storage.wsl_error = Some(error);
                self.storage.wsl_distros.clear();
                self.storage.selected_distro = None;
            }
        }
    }

    pub(crate) fn linux_mounted(
        &mut self,
        disk: Disk,
        partition: Partition,
        distro: String,
        result: Result<(PathBuf, bool), String>,
    ) {
        let pair = (disk.number, partition.number);
        self.storage.linux_busy.retain(|item| *item != pair);
        match result {
            Ok((path, writable)) => {
                let before = self
                    .storage
                    .linux_mounts
                    .iter()
                    .position(|record| (record.disk_number, record.partition_number) == pair)
                    .map(|i| self.storage.linux_mounts.remove(i));
                self.storage.linux_mounts.push(LinuxMount {
                    disk_number: disk.number,
                    disk_size: disk.size,
                    disk_serial: disk.serial,
                    partition_number: partition.number,
                    distro,
                    writable,
                });
                if let Err(error) = self.save_linux_mounts() {
                    self.notify(error);
                }
                if before.is_some() {
                    self.notify(if writable {
                        "The Linux partition is now read-write."
                    } else {
                        "The Linux partition is now read-only."
                    });
                } else {
                    self.navigate(self.active, path);
                }
            }
            Err(error) => self.notify(error),
        }
    }

    pub(crate) fn linux_unmounted(
        &mut self,
        disk: Disk,
        partition: Partition,
        distro: String,
        result: Result<String, String>,
    ) {
        let pair = (disk.number, partition.number);
        self.storage.linux_busy.retain(|item| *item != pair);
        match result {
            Ok(message) => {
                self.storage.linux_mounts.retain(|record| {
                    (
                        record.disk_number,
                        record.partition_number,
                        record.distro.as_str(),
                    ) != (disk.number, partition.number, distro.as_str())
                });
                if let Err(error) = self.save_linux_mounts() {
                    self.notify(format!("{message} {error}"));
                } else {
                    self.notify(message);
                }
            }
            Err(error) => self.notify(error),
        }
    }

    fn start_linux_mount(
        &mut self,
        disk: Disk,
        partition: Partition,
        distro: String,
        writable: bool,
        remount: bool,
    ) {
        if self
            .storage
            .linux_busy
            .contains(&(disk.number, partition.number))
        {
            return;
        }
        self.storage
            .linux_busy
            .push((disk.number, partition.number));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = if remount {
                crate::wsl::remount_partition(&distro, &disk, &partition, writable)
            } else {
                crate::wsl::mount_partition(&distro, &disk, &partition, writable)
            };
            if tx
                .send(Msg::LinuxMounted(disk, partition, distro, result))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    fn start_linux_unmount(&mut self, disk: Disk, partition: Partition, distro: String) {
        if self
            .storage
            .linux_busy
            .contains(&(disk.number, partition.number))
        {
            return;
        }
        self.storage
            .linux_busy
            .push((disk.number, partition.number));
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let result = crate::wsl::unmount_partition(&distro, &disk, &partition);
            if tx
                .send(Msg::LinuxUnmounted(disk, partition, distro, result))
                .is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn storage_loaded(&mut self, snap: Snapshot) {
        self.storage.loading = false;
        self.storage.snap = Some(snap);
        if self.storage.rescan_pending {
            self.storage.rescan_pending = false;
            self.load_storage();
        }
    }

    pub(crate) fn rescan_devices(&mut self) {
        self.load_places();
        if self.storage.loading {
            self.storage.rescan_pending = true;
            return;
        }
        self.load_storage();
    }

    /// Rescans drives shortly after Windows reports a device arriving or leaving.
    pub(crate) fn watch_devices(&mut self, ctx: &egui::Context) {
        if crate::keyhook::take_device_change() {
            self.storage.rescan_at = Some(Instant::now() + DEVICE_SETTLE);
        }
        if let Some(at) = self.storage.rescan_at {
            let now = Instant::now();
            if now >= at {
                self.storage.rescan_at = None;
                self.rescan_devices();
            } else {
                ctx.request_repaint_after(at - now);
            }
        }
    }

    pub(crate) fn drive_look(&self, letter: char, kind: crate::win::DriveKind) -> DriveLook {
        use crate::win::DriveKind as K;
        let mut look = DriveLook {
            icon: match kind {
                K::Optical => "💿",
                K::Network => "🌐",
                K::Removable => "🔌",
                _ => "💾",
            },
            alias_of: None,
            network: None,
            ejectable: matches!(kind, K::Removable | K::Optical),
            ejecting: self.storage.ejecting.contains(&letter),
            detail: None,
        };
        let Some(snap) = &self.storage.snap else {
            return look;
        };
        if let Some(m) = snap.mapping(letter) {
            match m.kind {
                MappingKind::Subst => {
                    look.icon = "↪";
                    look.alias_of = Some(m.target.clone());
                    look.ejectable = false;
                }
                MappingKind::Network => look.network = Some(m.target.clone()),
            }
            return look;
        }
        if let Some((disk, _, vol)) = snap.locate(letter) {
            look.icon = disk_icon(disk);
            look.ejectable = ejectable_disk(disk);
            let mut d = format!("{} · {}", disk.title(), disk.bus.name());
            if let Some(fs) = &vol.fs {
                d = format!("{} · {d}", fs.name());
            }
            if disk.health != Health::Healthy && disk.health != Health::Unknown {
                d.push_str(&format!(" · {}", health_text(disk.health).0));
            }
            look.detail = Some(d);
        } else if let Some(v) = snap.volumes.iter().find(|v| v.letter() == Some(letter))
            && v.drive_type == DriveType::Optical
        {
            look.ejectable = true;
        }
        look
    }

    /// Moves tabs off the drive and releases our folder watchers (they hold directory
    /// handles that would block the eject), then ejects on a worker thread.
    pub(crate) fn eject_drive(&mut self, letter: char) {
        if self.storage.ejecting.contains(&letter) {
            return;
        }
        if !self
            .drive_look(letter, crate::win::DriveKind::Unknown)
            .ejectable
        {
            self.notify(format!("{letter}: is not a removable or ejectable device."));
            return;
        }
        let on_drive = |p: &Path| {
            p.to_str()
                .and_then(|s| s.chars().next())
                .is_some_and(|c| c.eq_ignore_ascii_case(&letter))
                && p.to_str().is_some_and(|s| s.get(1..2) == Some(":"))
        };
        let home = dirs::home_dir()
            .map(crate::win::long_path)
            .unwrap_or_else(|| r"C:\".into());
        let mut moved = 0;
        for side in &mut self.sides {
            for tab in side.tabs.iter_mut() {
                if tab.path().is_some_and(on_drive) {
                    tab.pane.navigate(home.clone());
                    tab.watch.release();
                    moved += 1;
                }
            }
        }
        if moved > 0 {
            self.notify(format!(
                "Moved {moved} tab(s) off {letter}: so it can be ejected."
            ));
        }
        self.storage.ejecting.push(letter);
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let r = crate::winstorage::eject(letter);
            if tx.send(Msg::Ejected(letter, r)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn ejected(&mut self, letter: char, result: Result<(), String>) {
        self.storage.ejecting.retain(|&l| l != letter);
        match result {
            Ok(()) => {
                self.notify(format!("{letter}: can be safely removed."));
                self.rescan_devices();
            }
            Err(e) => self.notify(e),
        }
    }

    /// Ejects the drive of the active pane's folder (command palette).
    pub(crate) fn eject_current(&mut self) {
        let letter = self
            .current(self.active)
            .and_then(|p| p.to_str().map(str::to_owned))
            .filter(|s| s.get(1..2) == Some(":"))
            .and_then(|s| s.chars().next())
            .map(|c| c.to_ascii_uppercase());
        match letter {
            Some(l) => self.eject_drive(l),
            None => self.notify("This folder isn't on a drive that can be ejected."),
        }
    }

    pub(crate) fn mount_image(&mut self, path: PathBuf) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        thread::spawn(move || {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let msg = match crate::win::shell_verb(&path, "mount") {
                Ok(()) => format!("Mounting {name}…"),
                Err(e) => format!("Couldn't mount {name}: {e}"),
            };
            if tx.send(Msg::Notice(msg)).is_ok() {
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn open_storage(&mut self) {
        self.storage.open = true;
        if self.storage.snap.is_none() {
            self.load_storage();
        }
    }

    pub(crate) fn storage_window(&mut self, ctx: &egui::Context) {
        if !self.storage.open {
            return;
        }
        let mut open = true;
        let mut actions = Vec::new();
        self.storage.manage = self.settings.disk_management;
        egui::Window::new("Storage")
            .open(&mut open)
            .default_size([820.0, 560.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    if ui.button("⟳ Rescan").clicked() {
                        actions.push(Action::Rescan);
                    }
                    if self.storage.loading {
                        ui.spinner();
                    }
                    ui.separator();
                    if self.storage.wsl_loading {
                        ui.spinner();
                        ui.label("Checking WSL…");
                    } else if !self.storage.wsl_distros.is_empty() {
                        egui::ComboBox::from_label("Linux access via")
                            .selected_text(
                                self.storage
                                    .selected_distro
                                    .as_deref()
                                    .unwrap_or("Choose a distro"),
                            )
                            .show_ui(ui, |ui| {
                                for distro in &self.storage.wsl_distros {
                                    ui.selectable_value(
                                        &mut self.storage.selected_distro,
                                        Some(distro.clone()),
                                        distro,
                                    );
                                }
                            });
                    }
                    if let Some(s) = &self.storage.snap {
                        ui.label(
                            RichText::new(format!(
                                "{} disk(s) · {} volume(s) · right-click .iso/.vhd/.vhdx files to mount",
                                s.disks.len(),
                                s.volumes.len()
                            ))
                            .weak(),
                        );
                    }
                });
                ui.horizontal(|ui| {
                    ui.checkbox(&mut self.settings.disk_management, "Disk management")
                        .on_hover_text(
                            "Show Format, New partition, Resize and Delete. The disk Windows "
                                .to_owned()
                                + "runs from is never offered. Each change asks for administrator "
                                + "permission.",
                        );
                    if self.settings.disk_management {
                        ui.label(
                            RichText::new(
                                "Formatting and deleting erase data. Back up first.",
                            )
                            .color(ui.visuals().warn_fg_color),
                        );
                    }
                });
                if let Some(error) = &self.storage.wsl_error {
                    ui.label(RichText::new(error).color(Color32::LIGHT_RED));
                } else if !self.storage.wsl_loading && self.storage.wsl_distros.is_empty() {
                    ui.label(
                        RichText::new(
                            "Install a normal WSL 2 Linux distribution to browse Linux partitions. Docker Desktop's internal distribution is not supported.",
                        )
                        .weak(),
                    );
                }
                ui.separator();
                let Some(snap) = &self.storage.snap else {
                    ui.label("Reading disks…");
                    return;
                };
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for disk in &snap.disks {
                            disk_card(ui, snap, disk, &self.storage, &mut actions);
                            ui.add_space(10.0);
                        }
                        other_volumes(ui, snap, &self.storage, &mut actions);
                        aliases(ui, snap, &mut actions);
                    });
            });
        if !open {
            self.storage.open = false;
        }
        for a in actions {
            match a {
                Action::Open(p) => self.navigate(self.active, p),
                Action::Eject(l) => self.eject_drive(l),
                Action::Rescan => self.rescan_devices(),
                Action::Select(d, i) => self.storage.selected = Some((d, i)),
                Action::Health(d, title) => self.open_drive_health(d, title),
                Action::DiskOp(kind) => {
                    self.storage.disk_op = Some(crate::diskmgmt_ui::DiskOp::new(kind));
                }
                Action::AddMountPoint(volume) => {
                    let letter = self
                        .storage
                        .snap
                        .as_ref()
                        .and_then(available_letters)
                        .and_then(|letters| letters.first().copied())
                        .unwrap_or('D');
                    self.storage.dialog = Some(StorageDialog::AddMountPoint {
                        volume,
                        letter,
                        folder: r"C:\Mounts\NewVolume\".into(),
                        use_folder: false,
                    });
                }
                Action::RemoveMountPoint(path) => {
                    self.storage.dialog = Some(StorageDialog::RemoveMountPoint(path));
                }
                Action::MountLinux(disk, partition, distro, writable) => {
                    self.start_linux_mount(disk, partition, distro, writable, false);
                }
                Action::RemountLinux(disk, partition, distro, writable) => {
                    self.start_linux_mount(disk, partition, distro, writable, true);
                }
                Action::ConfirmWritable(disk, partition, distro, remount) => {
                    self.storage.dialog = Some(StorageDialog::LinuxWritable {
                        disk: Box::new(disk),
                        partition: Box::new(partition),
                        distro,
                        remount,
                    });
                }
                Action::UnmountLinux(disk, partition, distro) => {
                    self.start_linux_unmount(disk, partition, distro);
                }
            }
        }
        self.storage_dialog(ctx);
        if let Some(mut op) = self.storage.disk_op.take()
            && self.disk_op_dialog(ctx, &mut op)
        {
            self.storage.disk_op = Some(op);
        }
    }

    fn storage_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut dialog) = self.storage.dialog.clone() else {
            return;
        };
        let mut open = true;
        let mut cancel = false;
        let mut request = None;
        let mut linux_write = None;
        let title = match dialog {
            StorageDialog::AddMountPoint { .. } => "Add mount point",
            StorageDialog::RemoveMountPoint(_) => "Remove mount point",
            StorageDialog::LinuxWritable { .. } => "Write to a Linux partition?",
        };
        egui::Window::new(title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| match &mut dialog {
                StorageDialog::AddMountPoint {
                    volume,
                    letter,
                    folder,
                    use_folder,
                } => {
                    let available = self.storage.snap.as_ref().and_then(available_letters);
                    ui.label("Choose a drive letter or an existing empty folder.");
                    ui.horizontal(|ui| {
                        ui.radio_value(use_folder, false, "Drive letter");
                        ui.radio_value(use_folder, true, "Folder");
                    });
                    if *use_folder {
                        ui.add(egui::TextEdit::singleline(folder).desired_width(300.0));
                        ui.label(
                            RichText::new("The folder must already exist and be empty.")
                                .small()
                                .weak(),
                        );
                    } else if let Some(letters) = &available {
                        egui::ComboBox::from_label("Drive letter")
                            .selected_text(format!("{letter}:"))
                            .show_ui(ui, |ui| {
                                for &candidate in letters {
                                    ui.selectable_value(letter, candidate, format!("{candidate}:"));
                                }
                            });
                    } else {
                        ui.label("No unused drive letters are available.");
                    }
                    let target_ready = *use_folder
                        || available
                            .as_ref()
                            .is_some_and(|letters| letters.contains(letter));
                    if ui
                        .add_enabled(target_ready, egui::Button::new("Mount"))
                        .clicked()
                    {
                        request = Some(HelperAction::SetMountPoint {
                            volume_path: volume.clone(),
                            mount_point: if *use_folder {
                                folder.clone()
                            } else {
                                format!("{letter}:\\")
                            },
                        });
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                }
                StorageDialog::LinuxWritable {
                    disk,
                    partition,
                    distro,
                    remount,
                } => {
                    ui.set_max_width(460.0);
                    ui.label(
                        "Changes are written by WSL's Linux kernel, the same driver Linux uses, \
                         so ext4, Btrfs, XFS and F2FS are handled properly. Before you continue:",
                    );
                    ui.add_space(4.0);
                    for line in [
                        "• No other system may have this partition open. If Linux on this disk \
                         is hibernated or suspended, shut it down first, or its data can be lost.",
                        "• Files keep their Linux owners and permissions: you can change only \
                         what your WSL user may change.",
                        "• Unmount before unplugging the disk or starting Linux from it.",
                    ] {
                        ui.label(line);
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        let label = if *remount {
                            "Make writable"
                        } else {
                            "Mount read-write"
                        };
                        if ui.button(label).clicked() {
                            linux_write =
                                Some((disk.clone(), partition.clone(), distro.clone(), *remount));
                            cancel = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                }
                StorageDialog::RemoveMountPoint(path) => {
                    ui.label(format!(
                        "Remove {path}? This does not delete the volume's data."
                    ));
                    ui.horizontal(|ui| {
                        if ui.button("Remove mount point").clicked() {
                            request = Some(HelperAction::RemoveMountPoint {
                                mount_point: path.clone(),
                            });
                            cancel = true;
                        }
                        if ui.button("Cancel").clicked() {
                            cancel = true;
                        }
                    });
                }
            });
        open &= !cancel;
        if let Some((disk, partition, distro, remount)) = linux_write {
            self.start_linux_mount(*disk, *partition, distro, true, remount);
        }
        if !open || request.is_some() {
            self.storage.dialog = None;
        } else {
            self.storage.dialog = Some(dialog);
        }
        if let Some(action) = request {
            let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
            thread::spawn(move || {
                let result = crate::winhelper::perform(HelperRequest {
                    version: HELPER_PROTOCOL_VERSION,
                    action,
                });
                if tx.send(Msg::StorageOperation(result)).is_ok() {
                    ctx.request_repaint();
                }
            });
        }
    }
}

fn available_letters(snap: &Snapshot) -> Option<Vec<char>> {
    let occupied = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
    if occupied == 0 {
        return None;
    }
    let used = |letter: char| {
        occupied & (1 << (letter as u8 - b'A')) != 0
            || snap.volumes.iter().any(|v| v.letter() == Some(letter))
            || snap.mappings.iter().any(|m| m.letter == letter)
    };
    let letters: Vec<_> = ('D'..='Z').filter(|&letter| !used(letter)).collect();
    (!letters.is_empty()).then_some(letters)
}

fn disk_card(ui: &mut Ui, snap: &Snapshot, disk: &Disk, st: &Storage, actions: &mut Vec<Action>) {
    egui::Frame::group(ui.style()).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} {}", disk_icon(disk), disk.title())).strong());
            let media = match disk.media {
                MediaKind::Ssd => " · SSD",
                MediaKind::Hdd => " · HDD",
                MediaKind::Unknown => "",
            };
            let style = match disk.style {
                PartitionStyle::Gpt => "GPT",
                PartitionStyle::Mbr => "MBR",
                PartitionStyle::Raw => "Not initialized",
            };
            ui.label(
                RichText::new(format!(
                    "{}{media} · {} · {style}",
                    disk.bus.name(),
                    format_size(disk.size)
                ))
                .weak(),
            );
            let (h, c) = health_text(disk.health);
            if !h.is_empty() {
                ui.label(RichText::new(h).color(c));
            }
            if disk.bus != BusKind::FileBacked
                && ui
                    .small_button("Health…")
                    .on_hover_text("Temperature, wear, power-on time and error counters (SMART)")
                    .clicked()
            {
                actions.push(Action::Health(disk.number, disk.title()));
            }
            if ejectable_disk(disk)
                && let Some(l) = disk
                    .partitions
                    .iter()
                    .filter_map(|p| snap.volume_of(disk, p))
                    .find_map(Volume::letter)
            {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = st.ejecting.contains(&l);
                    let label = if disk.bus == BusKind::FileBacked {
                        if busy { "Detaching…" } else { "Detach" }
                    } else if busy {
                        "Ejecting…"
                    } else {
                        "⏏ Eject"
                    };
                    if ui.add_enabled(!busy, egui::Button::new(label)).clicked() {
                        actions.push(Action::Eject(l));
                    }
                });
            }
        });
        if let Some(img) = &disk.image {
            ui.label(RichText::new(format!("Image file: {img}")).small().weak());
        }
        let managed = st.manage && !crate::diskmgmt_ui::is_windows_disk(snap, disk);
        if st.manage && !managed {
            ui.label(
                RichText::new("Windows runs from this disk, so it can't be changed here.")
                    .small()
                    .weak(),
            );
        }
        if managed
            && disk.style == PartitionStyle::Raw
            && disk.partitions.is_empty()
            && ui.button("Initialize disk…").clicked()
        {
            actions.push(Action::DiskOp(crate::diskmgmt_ui::DiskOpKind::Initialize {
                disk: crate::diskmgmt_ui::disk_ref(disk),
                title: disk.title(),
            }));
        }
        let segs = disk.segments();
        partition_bar(ui, snap, disk, &segs, st, actions);
        ui.add_space(4.0);
        egui::Grid::new(("parts", disk.number))
            .striped(true)
            .num_columns(6)
            .spacing([14.0, 4.0])
            .show(ui, |ui| {
                for h in ["Partition", "Type", "Size", "Used", "Status", ""] {
                    ui.label(RichText::new(h).small().strong());
                }
                ui.end_row();
                for seg in &segs {
                    match *seg {
                        Segment::Free { offset, length } => {
                            swatch_label(ui, FREE_COLOR, "Unallocated".into());
                            ui.label("Free space");
                            ui.label(format_size(length));
                            ui.label("");
                            ui.label(RichText::new("Not part of any partition").weak());
                            match crate::diskmgmt_ui::aligned_free(offset, length) {
                                Some((offset, max))
                                    if managed
                                        && disk.style != PartitionStyle::Raw
                                        && ui.small_button("New partition…").clicked() =>
                                {
                                    actions.push(Action::DiskOp(
                                        crate::diskmgmt_ui::DiskOpKind::Create {
                                            disk: crate::diskmgmt_ui::disk_ref(disk),
                                            offset,
                                            max,
                                        },
                                    ));
                                }
                                _ => {
                                    ui.label("");
                                }
                            }
                        }
                        Segment::Partition(i) => {
                            partition_row(ui, snap, disk, i, st, actions);
                        }
                    }
                    ui.end_row();
                }
            });
    });
}

fn swatch_label(ui: &mut Ui, color: Color32, text: String) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter().rect_filled(r, 2.0, color);
        ui.label(text);
    });
}

fn partition_row(
    ui: &mut Ui,
    snap: &Snapshot,
    disk: &Disk,
    i: usize,
    st: &Storage,
    actions: &mut Vec<Action>,
) {
    let part = &disk.partitions[i];
    let vol = snap.volume_of(disk, part);
    let name = match vol {
        Some(v) if v.letter().is_some() || !v.label.is_empty() => volume_name(v),
        _ if !part.name.is_empty() => part.name.clone(),
        _ => format!("Partition {}", part.number),
    };
    let selected = st.selected == Some((disk.number, i));
    let resp = ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
        ui.painter()
            .rect_filled(r, 2.0, color_for(snap, disk, part));
        ui.selectable_label(selected, name.as_str())
    });
    if resp.inner.clicked() {
        actions.push(Action::Select(disk.number, i));
    }
    let mut tip = format!(
        "Partition {} · offset {} · {}",
        part.number,
        format_size(part.offset),
        part.ptype.name()
    );
    if let Some(v) = vol {
        tip.push_str(&format!("\n{}", v.path));
    }
    if let Some(fs) = &part.probed
        && !fs.uuid.is_empty()
    {
        tip.push_str(&format!("\nUUID {}", fs.uuid));
    }
    resp.inner.on_hover_text(tip);
    ui.label(snap.describe(disk, part));
    ui.label(format_size(part.length));
    match vol.and_then(|v| v.space).filter(|s| s.1 > 0) {
        Some((free, total)) => {
            let used = 1.0 - free as f32 / total as f32;
            ui.add(
                egui::ProgressBar::new(used)
                    .desired_width(90.0)
                    .text(format!("{} free", format_size(free))),
            );
        }
        None => {
            ui.label("");
        }
    }
    ui.label(status(snap, disk, part, vol));
    ui.horizontal(|ui| {
        let linux =
            part.ptype.is_linux() || part.probed.as_ref().is_some_and(|fs| fs.kind.is_linux());
        if linux {
            let pair = (disk.number, part.number);
            let busy = st.linux_busy.contains(&pair);
            let mounted = st.linux_mounts.iter().find(|mount| {
                mount.disk_number == disk.number
                    && mount.disk_size == disk.size
                    && mount.disk_serial == disk.serial
                    && mount.partition_number == part.number
            });
            if let Some(mount) = mounted {
                let distro = mount.distro.clone();
                let path = crate::wsl::mount_path(&distro, disk.number, part.number);
                if ui.small_button("Open Linux").clicked() {
                    actions.push(Action::Open(path));
                }
                ui.label(
                    RichText::new(if mount.writable {
                        "read-write"
                    } else {
                        "read-only"
                    })
                    .small()
                    .weak(),
                );
                if mount.writable {
                    if ui
                        .add_enabled(!busy, egui::Button::new("Make read-only"))
                        .clicked()
                    {
                        actions.push(Action::RemountLinux(
                            disk.clone(),
                            part.clone(),
                            distro.clone(),
                            false,
                        ));
                    }
                } else if ui
                    .add_enabled(!busy, egui::Button::new("Make writable…"))
                    .clicked()
                {
                    actions.push(Action::ConfirmWritable(
                        disk.clone(),
                        part.clone(),
                        distro.clone(),
                        true,
                    ));
                }
                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(if busy { "Working…" } else { "Unmount" }),
                    )
                    .clicked()
                {
                    actions.push(Action::UnmountLinux(disk.clone(), part.clone(), distro));
                }
            } else {
                let blocked = linux_mount_block(snap, disk, part);
                let enabled = !busy && st.selected_distro.is_some() && blocked.is_none();
                let why = blocked.unwrap_or("Select a normal WSL 2 distribution first.");
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(if busy {
                            "Mounting…"
                        } else {
                            "Mount read-only"
                        }),
                    )
                    .on_disabled_hover_text(why)
                    .clicked()
                    && let Some(distro) = &st.selected_distro
                {
                    actions.push(Action::MountLinux(
                        disk.clone(),
                        part.clone(),
                        distro.clone(),
                        false,
                    ));
                }
                if !busy
                    && ui
                        .add_enabled(enabled, egui::Button::new("Mount read-write…"))
                        .on_disabled_hover_text(why)
                        .clicked()
                    && let Some(distro) = &st.selected_distro
                {
                    actions.push(Action::ConfirmWritable(
                        disk.clone(),
                        part.clone(),
                        distro.clone(),
                        false,
                    ));
                }
            }
        }
        if st.manage && !part.ptype.is_system() && !crate::diskmgmt_ui::is_windows_disk(snap, disk)
        {
            use crate::diskmgmt_ui::{DiskOpKind, free_after, part_ref};
            let pr = part_ref(disk, part);
            if ui.small_button("Format…").clicked() {
                actions.push(Action::DiskOp(DiskOpKind::Format {
                    part: pr,
                    name: name.clone(),
                }));
            }
            if ui.small_button("Resize…").clicked() {
                actions.push(Action::DiskOp(DiskOpKind::Resize {
                    part: pr,
                    name: name.clone(),
                    used: vol.and_then(|v| v.space).map(|(free, total)| total - free),
                    max: part.length + free_after(disk, i),
                }));
            }
            if ui.small_button("Delete…").clicked() {
                actions.push(Action::DiskOp(DiskOpKind::Delete {
                    part: pr,
                    name: name.clone(),
                }));
            }
        }
        if let Some(v) = vol {
            if let Some(mp) = v.mount_points.first()
                && ui.small_button("Open").clicked()
            {
                actions.push(Action::Open(PathBuf::from(mp)));
            }
            if v.fs.is_some()
                && !part.ptype.is_system()
                && ui.small_button("Add mount point…").clicked()
            {
                actions.push(Action::AddMountPoint(v.path.clone()));
            }
            for mount_point in &v.mount_points {
                if part.ptype.is_system() {
                    continue;
                }
                if mount_point.len() <= 3
                    && mount_point
                        .chars()
                        .next()
                        .is_some_and(|letter| !letter.eq_ignore_ascii_case(&'C'))
                {
                    if ui
                        .small_button(format!("Remove {}:", mount_point.chars().next().unwrap()))
                        .clicked()
                    {
                        actions.push(Action::RemoveMountPoint(mount_point.clone()));
                    }
                } else if mount_point.len() > 3 && ui.small_button("Remove folder mount").clicked()
                {
                    actions.push(Action::RemoveMountPoint(mount_point.clone()));
                }
            }
        }
    });
}

fn linux_mount_block(snap: &Snapshot, disk: &Disk, partition: &Partition) -> Option<&'static str> {
    if partition
        .probed
        .as_ref()
        .is_some_and(|fs| !fs.kind.mountable_in_wsl())
    {
        return Some("This Linux partition is a container, swap, or unsupported filesystem.");
    }
    if disk.removable || matches!(disk.bus, BusKind::Usb | BusKind::Sd | BusKind::Mmc) {
        return Some("WSL disk mounting does not support USB/SD removable devices.");
    }
    if disk.partitions.iter().any(|part| part.ptype.is_system()) {
        return Some("A disk containing a Windows system partition is protected.");
    }
    if snap.volumes.iter().any(|volume| {
        !volume.mount_points.is_empty()
            && volume
                .extents
                .iter()
                .any(|extent| extent.disk == disk.number)
    }) {
        return Some("This disk has a Windows-mounted volume. Unmount it in Windows first.");
    }
    None
}

fn partition_bar(
    ui: &mut Ui,
    snap: &Snapshot,
    disk: &Disk,
    segs: &[Segment],
    st: &Storage,
    actions: &mut Vec<Action>,
) {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(vec2(width, 36.0), Sense::hover());
    if segs.is_empty() {
        ui.painter().rect_filled(rect, 3.0, FREE_COLOR);
        return;
    }
    let len = |s: &Segment| match *s {
        Segment::Free { length, .. } => length,
        Segment::Partition(i) => disk.partitions[i].length,
    };
    let total: u64 = segs.iter().map(len).sum::<u64>().max(1);
    const MIN_W: f32 = 26.0;
    let n = segs.len() as f32;
    let spare = (width - n * MIN_W).max(0.0);
    let mut x = rect.left();
    for (k, seg) in segs.iter().enumerate() {
        let w = if spare > 0.0 {
            MIN_W + spare * len(seg) as f32 / total as f32
        } else {
            width / n
        };
        let r = egui::Rect::from_min_size(egui::pos2(x, rect.top()), vec2(w, rect.height()));
        x += w;
        let resp = ui.interact(
            r,
            ui.scope_id().with(("seg", disk.number, k)),
            Sense::click(),
        );
        let (fill, line1, tip) = match *seg {
            Segment::Free { length, .. } => (
                FREE_COLOR,
                String::new(),
                format!("Unallocated · {}", format_size(length)),
            ),
            Segment::Partition(i) => {
                let p = &disk.partitions[i];
                let vol = snap.volume_of(disk, p);
                let l1 = vol
                    .and_then(Volume::letter)
                    .map(|l| format!("{l}:"))
                    .unwrap_or_else(|| snap.describe(disk, p));
                let tip = format!(
                    "{} · {} · {}",
                    vol.map(volume_name)
                        .unwrap_or_else(|| format!("Partition {}", p.number)),
                    snap.describe(disk, p),
                    format_size(p.length)
                );
                if resp.clicked() {
                    actions.push(Action::Select(disk.number, i));
                }
                (color_for(snap, disk, p), l1, tip)
            }
        };
        let selected =
            matches!(*seg, Segment::Partition(i) if st.selected == Some((disk.number, i)));
        let inner = r.shrink(1.0);
        let painter = ui.painter_at(inner);
        painter.rect_filled(
            inner,
            3.0,
            if resp.hovered() {
                fill.gamma_multiply(1.25)
            } else {
                fill
            },
        );
        if selected {
            painter.rect_stroke(
                inner,
                3.0,
                Stroke::new(2.0, Color32::WHITE),
                StrokeKind::Inside,
            );
        }
        let size = format_size(len(seg));
        let font = egui::FontId::proportional(11.0);
        if w > 44.0 {
            painter.text(
                inner.center_top() + vec2(0.0, 4.0),
                egui::Align2::CENTER_TOP,
                line1,
                font.clone(),
                Color32::WHITE,
            );
            painter.text(
                inner.center_bottom() - vec2(0.0, 4.0),
                egui::Align2::CENTER_BOTTOM,
                size,
                font,
                Color32::from_white_alpha(200),
            );
        }
        resp.on_hover_text(tip);
    }
}

/// Optical drives and mounted ISO images (not part of any listed disk).
fn other_volumes(ui: &mut Ui, snap: &Snapshot, st: &Storage, actions: &mut Vec<Action>) {
    let others: Vec<&Volume> = snap
        .volumes
        .iter()
        .filter(|v| {
            !v.extents
                .iter()
                .any(|e| snap.disks.iter().any(|d| d.number == e.disk))
        })
        .collect();
    if others.is_empty() {
        return;
    }
    ui.label(RichText::new("Optical drives and disc images").strong());
    egui::Grid::new("other-volumes")
        .striped(true)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for v in others {
                let icon = if v.drive_type == DriveType::Optical {
                    "💿"
                } else {
                    "💾"
                };
                ui.label(format!("{icon} {}", volume_name(v)));
                ui.label(v.fs.as_ref().map_or("No disc", |f| f.name()));
                ui.label(v.space.map(|s| format_size(s.1)).unwrap_or_default());
                ui.horizontal(|ui| {
                    if let Some(mp) = v.mount_points.first()
                        && v.fs.is_some()
                        && ui.small_button("Open").clicked()
                    {
                        actions.push(Action::Open(PathBuf::from(mp)));
                    }
                    if v.fs.is_some()
                        && v.drive_type != DriveType::Optical
                        && ui.small_button("Add mount point…").clicked()
                    {
                        actions.push(Action::AddMountPoint(v.path.clone()));
                    }
                    if let Some(l) = v.letter() {
                        let busy = st.ejecting.contains(&l);
                        if ui
                            .add_enabled(!busy, egui::Button::new("⏏ Eject").small())
                            .clicked()
                        {
                            actions.push(Action::Eject(l));
                        }
                    }
                });
                ui.end_row();
            }
        });
    ui.add_space(10.0);
}

fn aliases(ui: &mut Ui, snap: &Snapshot, actions: &mut Vec<Action>) {
    if snap.mappings.is_empty() {
        return;
    }
    ui.label(RichText::new("Drive letter aliases").strong());
    egui::Grid::new("aliases")
        .striped(true)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            for m in &snap.mappings {
                let (icon, kind) = match m.kind {
                    MappingKind::Subst => (
                        "↪",
                        "Folder alias (subst) — shares the target drive's space",
                    ),
                    MappingKind::Network => ("🌐", "Network drive"),
                };
                ui.label(format!("{icon} {}:", m.letter));
                ui.label(if m.target.is_empty() {
                    "(disconnected)"
                } else {
                    m.target.as_str()
                });
                ui.label(RichText::new(kind).weak());
                if !m.target.is_empty() && ui.small_button("Open target").clicked() {
                    actions.push(Action::Open(PathBuf::from(&m.target)));
                }
                ui.end_row();
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use lucis_rover_storage::{Extent, FsKind, parttype::PartType};

    #[test]
    fn folder_mounts_do_not_look_like_duplicate_drive_letters() {
        let disk = Disk {
            number: 0,
            model: String::new(),
            serial: String::new(),
            bus: BusKind::Nvme,
            media: MediaKind::Unknown,
            removable: false,
            size: 1024,
            sector_size: 512,
            style: PartitionStyle::Gpt,
            usable: (0, 1024),
            partitions: Vec::new(),
            health: Health::Unknown,
            image: None,
        };
        let part = Partition {
            number: 1,
            offset: 0,
            length: 1,
            ptype: PartType::Mbr(0x07),
            name: String::new(),
            probed: None,
        };
        let volume = |path: &str, mount_points: Vec<String>| Volume {
            path: path.into(),
            mount_points,
            label: String::new(),
            fs: Some(FsKind::Ntfs),
            space: None,
            extents: vec![Extent {
                disk: 0,
                offset: 0,
                length: 1,
            }],
            drive_type: DriveType::Fixed,
        };
        let folder_mount = volume(r"\\?\Volume{one}\", vec![r"C:\Mounts\data\".into()]);
        let unmounted = volume(r"\\?\Volume{two}\", Vec::new());
        let snap = Snapshot {
            disks: vec![disk.clone()],
            volumes: vec![folder_mount.clone(), unmounted],
            mappings: Vec::new(),
        };

        assert_eq!(
            status(&snap, &disk, &part, Some(&folder_mount)),
            r"C:\Mounts\data\"
        );
    }
}
