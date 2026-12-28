//! Storage dashboard (disks, partition bars, volumes, drive aliases), device-change refresh,
//! and safe eject.

use std::path::PathBuf;

use eframe::egui::{self, Color32, RichText, Sense, Stroke, StrokeKind, Ui, vec2};
use lucis_rover_core::format::format_size;
use lucis_rover_storage::{
    BusKind, Disk, DriveType, Health, MappingKind, MediaKind, Partition, PartitionStyle, Segment,
    Snapshot, Volume, helper::HelperAction,
};

pub(crate) use super::state::Storage;
use super::state::*;

pub(super) enum Action {
    Open(PathBuf),
    Eject(char),
    Rescan,
    Select(u32, usize),
    /// Open the drive-health window with the selected physical disk identity.
    Health(Disk, String),
    DiskOp(crate::diskmgmt_ui::DiskOpKind),
    AddMountPoint(String),
    RemoveMountPoint {
        volume_path: String,
        mount_point: String,
    },
    /// The last field: read-write.
    MountLinux(Disk, Partition, String, bool),
    RemountLinux(Disk, Partition, String, bool),
    UnmountLinux(Disk, Partition, String),
    CheckLinux(Disk, Partition, String),
    RetrySave,
    ForgetLinux(LinuxMount),
    /// Ask before mounting (or switching) read-write; the last field: already mounted.
    ConfirmWritable(Disk, Partition, String, bool),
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

pub(super) fn health_text(h: Health) -> (&'static str, Color32) {
    match h {
        Health::Healthy => ("● Healthy", Color32::from_rgb(80, 180, 90)),
        Health::Warning => ("▲ Warning", Color32::from_rgb(230, 170, 40)),
        Health::Unhealthy => ("✖ Failing — back up now", Color32::from_rgb(220, 70, 60)),
        Health::Unknown => ("", Color32::GRAY),
    }
}

pub(super) fn disk_icon(d: &Disk) -> &'static str {
    match d.bus {
        BusKind::Usb => "🔌",
        BusKind::FileBacked | BusKind::Virtual => "📀",
        BusKind::Sd | BusKind::Mmc => "💳",
        _ => "💾",
    }
}

pub(super) fn show(
    ctx: &egui::Context,
    storage: &mut Storage,
    disk_management: &mut bool,
) -> Option<Vec<Action>> {
    if !storage.open {
        return None;
    }
    let mut actions = Vec::new();
    storage.manage = *disk_management;
    let open = crate::ui::widgets::tool_window(
        ctx,
        "storage",
        "Storage",
        [820.0, 560.0],
        [560.0, 360.0],
        None,
        |ui| {
            ui.horizontal(|ui| {
                if crate::ui::widgets::ghost_button(ui, &crate::theme::Theme::get(ui.ctx()), Some(crate::theme::glyph::REFRESH), "Rescan", false).clicked() {
                    actions.push(Action::Rescan);
                }
                if storage.inventory_loading() {
                    ui.spinner();
                }
                ui.separator();
                if storage.distributions_loading() {
                    ui.spinner();
                    ui.label("Checking WSL…");
                } else if !storage.wsl_distros.is_empty() {
                    egui::ComboBox::from_label("Linux access via")
                        .selected_text(
                            storage
                                .selected_distro
                                .as_deref()
                                .unwrap_or("Choose a distro"),
                        )
                        .show_ui(ui, |ui| {
                            for distro in &storage.wsl_distros {
                                ui.selectable_value(
                                    &mut storage.selected_distro,
                                    Some(distro.clone()),
                                    distro,
                                );
                            }
                        });
                }
                if let Some(s) = &storage.snap {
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
                ui.checkbox(disk_management, "Disk management")
                    .on_hover_text(
                        "Show Format, New partition, Resize and Delete. The disk Windows "
                            .to_owned()
                            + "runs from is never offered. Each change asks for administrator "
                            + "permission.",
                    );
                if *disk_management {
                    ui.label(
                        RichText::new("Formatting and deleting erase data. Back up first.")
                            .color(ui.visuals().warn_fg_color),
                    );
                }
            });
            if let Some(error) = storage.inventory_error() {
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
            }
            if let Some(error) = storage.action_error() {
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
            }
            if let Some(error) = storage.persistence_error() {
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
                if ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::REFRESH,
                        "Retry saving mount state",
                    ))
                    .clicked()
                {
                    actions.push(Action::RetrySave);
                }
            }
            if let Some(error) = &storage.wsl_error {
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
            } else if !storage.distributions_loading() && storage.wsl_distros.is_empty() {
                ui.label(
                    RichText::new(
                        "Install a normal WSL 2 Linux distribution to browse Linux partitions. Docker Desktop's internal distribution is not supported.",
                    )
                    .weak(),
                );
            }
            ui.separator();
            let Some(snap) = &storage.snap else {
                ui.label(if storage.inventory_loading() {
                    "Reading disks…"
                } else {
                    "No disk inventory is available. Use Rescan to retry."
                });
                return;
            };
            egui::ScrollArea::vertical()
                .auto_shrink(false)
                .show(ui, |ui| {
                    for disk in &snap.disks {
                        disk_card(ui, snap, disk, storage, &mut actions);
                        ui.add_space(10.0);
                    }
                    orphaned_records(ui, snap, storage, &mut actions);
                    other_volumes(ui, snap, storage, &mut actions);
                    aliases(ui, snap, &mut actions);
                });
        },
    );
    if !open {
        storage.open = false;
    }

    Some(actions)
}

pub(super) struct DialogOutcome {
    pub(super) open: bool,
    pub(super) request: Option<HelperAction>,
    pub(super) linux_write: Option<(Box<Disk>, Box<Partition>, String, bool)>,
}

pub(super) fn dialog(
    ctx: &egui::Context,
    dialog: &mut StorageDialog,
    snapshot: Option<&Snapshot>,
) -> DialogOutcome {
    let mut open = true;
    let mut cancel = false;
    let mut request = None;
    let mut linux_write = None;
    let title = match dialog {
        StorageDialog::AddMountPoint { .. } => "Add mount point",
        StorageDialog::RemoveMountPoint { .. } => "Remove mount point",
        StorageDialog::LinuxWritable { .. } => "Write to a Linux partition?",
    };
    egui::Window::new(title)
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .show(ctx, |ui| match dialog {
            StorageDialog::AddMountPoint {
                volume,
                letter,
                folder,
                use_folder,
            } => {
                let available = snapshot.and_then(available_letters);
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
                    .add_enabled(
                        target_ready,
                        crate::ui::widgets::icon_text(crate::theme::glyph::MAP_DRIVE, "Mount"),
                    )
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
                if ui
                    .add(crate::ui::widgets::icon_text(
                        crate::theme::glyph::CLOSE,
                        "Cancel",
                    ))
                    .clicked()
                {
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
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::UNLOCK,
                            label,
                        ))
                        .clicked()
                    {
                        linux_write =
                            Some((disk.clone(), partition.clone(), distro.clone(), *remount));
                        cancel = true;
                    }
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::CLOSE,
                            "Cancel",
                        ))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            }
            StorageDialog::RemoveMountPoint {
                volume_path,
                mount_point: path,
            } => {
                ui.label(format!(
                    "Remove {path}? This does not delete the volume's data."
                ));
                ui.horizontal(|ui| {
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::REMOVE,
                            "Remove mount point",
                        ))
                        .clicked()
                    {
                        request = Some(HelperAction::RemoveMountPoint {
                            volume_path: volume_path.clone(),
                            mount_point: path.clone(),
                        });
                        cancel = true;
                    }
                    if ui
                        .add(crate::ui::widgets::icon_text(
                            crate::theme::glyph::CLOSE,
                            "Cancel",
                        ))
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            }
        });
    open &= !cancel;

    DialogOutcome {
        open,
        request,
        linux_write,
    }
}

pub(super) fn available_letters(snap: &Snapshot) -> Option<Vec<char>> {
    let occupied = lucis_rover_platform::fs::volume::logical_drive_mask();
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
                PartitionStyle::Unknown => "Layout unavailable",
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
                    .add(
                        crate::ui::widgets::icon_text(crate::theme::glyph::SHIELD, "Health…")
                            .small(),
                    )
                    .on_hover_text("Temperature, wear, power-on time and error counters (SMART)")
                    .clicked()
            {
                actions.push(Action::Health(disk.clone(), disk.title()));
            }
            if ejectable_disk(disk)
                && let Some(l) = disk
                    .partitions
                    .iter()
                    .filter_map(|p| snap.volume_of(disk, p))
                    .find_map(Volume::letter)
            {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let busy = st.ejecting(l);
                    let label = if disk.bus == BusKind::FileBacked {
                        if busy { "Detaching…" } else { "Detach" }
                    } else if busy {
                        "Ejecting…"
                    } else {
                        "Eject"
                    };
                    if ui
                        .add_enabled(
                            !st.actions_running(),
                            crate::ui::widgets::icon_text(crate::theme::glyph::EJECT, label),
                        )
                        .clicked()
                    {
                        actions.push(Action::Eject(l));
                    }
                });
            }
        });
        if let Some(img) = &disk.image {
            ui.label(RichText::new(format!("Image file: {img}")).small().weak());
        }
        let blocked = st.manage.then(|| disk_change_block(snap, disk)).flatten();
        let managed = st.manage && blocked.is_none();
        if let Some(reason) = blocked {
            ui.label(RichText::new(reason).small().weak());
        }
        if managed
            && disk.style == PartitionStyle::Raw
            && disk.partitions.is_empty()
            && ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::DRIVE,
                    "Initialize disk…",
                ))
                .clicked()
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
                                        && matches!(
                                            disk.style,
                                            PartitionStyle::Gpt | PartitionStyle::Mbr
                                        )
                                        && ui
                                            .add(
                                                crate::ui::widgets::icon_text(
                                                    crate::theme::glyph::ADD,
                                                    "New partition…",
                                                )
                                                .small(),
                                            )
                                            .clicked() =>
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
    // Wraps so the last button (Unmount for a mounted Linux partition) stays inside the dialog.
    ui.horizontal_wrapped(|ui| {
        let linux =
            part.ptype.is_linux() || part.probed.as_ref().is_some_and(|fs| fs.kind.is_linux());
        if linux {
            let busy = st.linux_busy(disk.number, part.number);
            let available = !st.actions_running();
            let mounted = st.linux_mounts.iter().find(|mount| {
                mount.disk_number == disk.number
                    && mount.disk_size == disk.size
                    && mount.disk_serial == disk.serial
                    && mount.partition_number == part.number
            });
            if let Some(mount) = mounted {
                let distro = mount.distro.clone();
                if ui
                    .add_enabled(
                        available,
                        egui::Button::new(if busy { "Working…" } else { "Check mount" }).small(),
                    )
                    .on_hover_text("Read-only check of the current source and access mode. This does not stop or prove the exit of an earlier Linux command.")
                    .clicked()
                {
                    actions.push(Action::CheckLinux(
                        disk.clone(),
                        part.clone(),
                        distro.clone(),
                    ));
                }
                if mount.uncertain {
                    ui.label(
                        RichText::new("Mount state unknown")
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    );
                    if ui
                        .add_enabled(available, crate::ui::widgets::icon_text(crate::theme::glyph::DELETE, "Forget record").small())
                        .on_hover_text("Removes Lucis Rover's record of this Linux mount without running a Linux command. Use it only when the disk is no longer attached to WSL: restarting Windows or running wsl --shutdown detaches every disk.")
                        .clicked()
                    {
                        actions.push(Action::ForgetLinux(mount.clone()));
                    }
                    return;
                }
                let path = crate::wsl::mount_path(&distro, disk.number, part.number);
                if ui
                    .add_enabled(available, crate::ui::widgets::icon_text(crate::theme::glyph::LINUX, "Open Linux").small())
                    .clicked()
                {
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
                        .add_enabled(available, crate::ui::widgets::icon_text(crate::theme::glyph::LOCK, "Make read-only"))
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
                    .add_enabled(available, crate::ui::widgets::icon_text(crate::theme::glyph::UNLOCK, "Make writable…"))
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
                        available,
                        egui::Button::new(if busy { "Working…" } else { "Unmount" }),
                    )
                    .clicked()
                {
                    actions.push(Action::UnmountLinux(disk.clone(), part.clone(), distro));
                }
            } else {
                let blocked = linux_mount_block(snap, disk, part);
                let enabled = available && st.selected_distro.is_some() && blocked.is_none();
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
                        .add_enabled(enabled, crate::ui::widgets::icon_text(crate::theme::glyph::UNLOCK, "Mount read-write…"))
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
        if st.manage && !part.ptype.is_system() && disk_change_block(snap, disk).is_none() {
            use crate::diskmgmt_ui::{DiskOpKind, free_after, part_ref};
            let pr = part_ref(disk, part);
            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DRIVE, "Format…").small()).clicked() {
                actions.push(Action::DiskOp(DiskOpKind::Format {
                    part: pr.clone(),
                    name: name.clone(),
                }));
            }
            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::RESIZE, "Resize…").small()).clicked() {
                actions.push(Action::DiskOp(DiskOpKind::Resize {
                    part: pr.clone(),
                    name: name.clone(),
                    used: vol.and_then(|v| v.space).map(|(free, total)| total - free),
                    max: part.length + free_after(disk, i),
                }));
            }
            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::DELETE, "Delete…").small()).clicked() {
                actions.push(Action::DiskOp(DiskOpKind::Delete {
                    part: pr,
                    name: name.clone(),
                }));
            }
        }
        if let Some(v) = vol {
            if let Some(mp) = v.mount_points.first()
                && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::OPEN, "Open").small()).clicked()
            {
                actions.push(Action::Open(PathBuf::from(mp)));
            }
            if v.fs.is_some()
                && !part.ptype.is_system()
                && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::ADD, "Add mount point…").small()).clicked()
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
                        .add(crate::ui::widgets::icon_text(crate::theme::glyph::REMOVE, &format!("Remove {}:", mount_point.chars().next().unwrap())).small())
                        .clicked()
                    {
                        actions.push(Action::RemoveMountPoint {
                            volume_path: v.path.clone(),
                            mount_point: mount_point.clone(),
                        });
                    }
                } else if mount_point.len() > 3 && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::REMOVE, "Remove folder mount").small()).clicked()
                {
                    actions.push(Action::RemoveMountPoint {
                        volume_path: v.path.clone(),
                        mount_point: mount_point.clone(),
                    });
                }
            }
        }
    });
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
        let fill = if disk.style == PartitionStyle::Unknown {
            ui.visuals().faint_bg_color
        } else {
            FREE_COLOR
        };
        ui.painter().rect_filled(rect, 3.0, fill);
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
fn orphaned_records(ui: &mut Ui, snap: &Snapshot, st: &Storage, actions: &mut Vec<Action>) {
    let records = st.orphaned_linux_records(snap);
    if records.is_empty() {
        return;
    }
    ui.strong("Linux mount records without a partition");
    ui.label(
        RichText::new(
            "These partitions were mounted in WSL but are no longer on this computer as recorded, so they can't be checked or unmounted here. Until a record is forgotten, its disk can't be ejected or changed.",
        )
        .small()
        .weak(),
    );
    for record in records {
        ui.horizontal_wrapped(|ui| {
            ui.label(format!(
                "Disk {} partition {} in {}",
                record.disk_number, record.partition_number, record.distro
            ));
            if ui
                .add_enabled(!st.actions_running(), crate::ui::widgets::icon_text(crate::theme::glyph::DELETE, "Forget record").small())
                .on_hover_text("Removes Lucis Rover's record of this Linux mount without running a Linux command. Use it only when the disk is no longer attached to WSL: restarting Windows or running wsl --shutdown detaches every disk.")
                .clicked()
            {
                actions.push(Action::ForgetLinux(record.clone()));
            }
        });
    }
    ui.add_space(10.0);
}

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
                        && ui
                            .add(
                                crate::ui::widgets::icon_text(crate::theme::glyph::OPEN, "Open")
                                    .small(),
                            )
                            .clicked()
                    {
                        actions.push(Action::Open(PathBuf::from(mp)));
                    }
                    if v.fs.is_some()
                        && v.drive_type != DriveType::Optical
                        && ui
                            .add(
                                crate::ui::widgets::icon_text(
                                    crate::theme::glyph::ADD,
                                    "Add mount point…",
                                )
                                .small(),
                            )
                            .clicked()
                    {
                        actions.push(Action::AddMountPoint(v.path.clone()));
                    }
                    if let Some(l) = v.letter()
                        && ui
                            .add_enabled(
                                !st.actions_running(),
                                crate::ui::widgets::icon_text(crate::theme::glyph::EJECT, "Eject")
                                    .small(),
                            )
                            .clicked()
                    {
                        actions.push(Action::Eject(l));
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
                ui.label(if m.target.as_os_str().is_empty() {
                    "(disconnected)".into()
                } else {
                    m.target.to_string_lossy()
                });
                ui.label(RichText::new(kind).weak());
                if !m.target.as_os_str().is_empty()
                    && ui
                        .add(
                            crate::ui::widgets::icon_text(crate::theme::glyph::OPEN, "Open target")
                                .small(),
                        )
                        .clicked()
                {
                    actions.push(Action::Open(m.target.clone()));
                }
                ui.end_row();
            }
        });
}
