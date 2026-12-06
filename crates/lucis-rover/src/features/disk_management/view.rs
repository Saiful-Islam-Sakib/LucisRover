//! Disk management in the Storage window: format, create, delete and resize partitions and
//! initialize blank disks. Off until the user turns it on; the disk Windows runs from is never
//! offered; erasing anything needs "ERASE" typed. The work is done by the elevated helper, which
//! re-checks everything (see `lucis-rover-helper/src/diskadmin.rs`).

use std::thread;

use eframe::egui::{self, RichText};
use lucis_rover_core::format::format_size;
use lucis_rover_storage::{
    Disk, Partition, Segment, Snapshot,
    helper::{
        DiskRef, FsChoice, HELPER_PROTOCOL_VERSION, HelperAction, HelperRequest, PartRef,
        label_problem,
    },
};

use crate::app::{App, Msg};

const MIB: u64 = 1 << 20;
const GB: f64 = (1u64 << 30) as f64;
pub(crate) const CONFIRM_WORD: &str = "ERASE";

#[derive(Clone, Debug)]
pub(crate) enum DiskOpKind {
    Format {
        part: PartRef,
        name: String,
    },
    Create {
        disk: DiskRef,
        /// Free range, already aligned to 1 MiB.
        offset: u64,
        max: u64,
    },
    Delete {
        part: PartRef,
        name: String,
    },
    Resize {
        part: PartRef,
        name: String,
        /// Bytes in use (can't shrink below), when known.
        used: Option<u64>,
        max: u64,
    },
    Initialize {
        disk: DiskRef,
        title: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct DiskOp {
    pub kind: DiskOpKind,
    fs: FsChoice,
    label: String,
    quick: bool,
    size_gb: String,
    confirm: String,
    error: Option<String>,
}

impl DiskOp {
    pub fn new(kind: DiskOpKind) -> Self {
        let size_gb = match &kind {
            DiskOpKind::Create { max, .. } => gb_text(*max),
            DiskOpKind::Resize { part, .. } => gb_text(part.length),
            _ => String::new(),
        };
        Self {
            kind,
            fs: FsChoice::Ntfs,
            label: String::new(),
            quick: true,
            size_gb,
            confirm: String::new(),
            error: None,
        }
    }

    fn erases(&self) -> bool {
        matches!(
            self.kind,
            DiskOpKind::Format { .. } | DiskOpKind::Delete { .. } | DiskOpKind::Initialize { .. }
        )
    }
}

fn gb_text(bytes: u64) -> String {
    format!("{:.2}", bytes as f64 / GB)
}

/// Parses a size in GB, rounded down to whole MiB.
fn parse_gb(text: &str) -> Option<u64> {
    let gb: f64 = text.trim().replace(',', ".").parse().ok()?;
    (gb.is_finite() && gb > 0.0).then(|| ((gb * GB) as u64) / MIB * MIB)
}

pub(crate) fn disk_ref(d: &Disk) -> DiskRef {
    DiskRef {
        number: d.number,
        size: d.size,
    }
}

pub(crate) fn part_ref(d: &Disk, p: &Partition) -> PartRef {
    PartRef {
        disk: disk_ref(d),
        number: p.number,
        offset: p.offset,
        length: p.length,
    }
}

/// The disk Windows runs from: it holds the Windows folder's volume or an EFI/recovery
/// partition. Disk management never touches it.
pub(crate) fn is_windows_disk(snap: &Snapshot, disk: &Disk) -> bool {
    let windows_root = std::env::var("SystemRoot")
        .ok()
        .and_then(|r| r.get(..3).map(str::to_ascii_uppercase))
        .unwrap_or_else(|| r"C:\".into());
    disk.partitions.iter().any(|p| {
        p.ptype.is_system()
            || snap.volume_of(disk, p).is_some_and(|v| {
                v.mount_points
                    .iter()
                    .any(|m| m.to_ascii_uppercase() == windows_root)
            })
    })
}

/// Free space right after partition `i` (for growing it).
pub(crate) fn free_after(disk: &Disk, i: usize) -> u64 {
    let segs = disk.segments();
    segs.iter()
        .position(|s| *s == Segment::Partition(i))
        .and_then(|k| segs.get(k + 1))
        .map_or(0, |s| match s {
            Segment::Free { length, .. } => *length,
            Segment::Partition(_) => 0,
        })
}

/// A free range trimmed to whole MiB, or `None` when too small for a partition.
pub(crate) fn aligned_free(offset: u64, length: u64) -> Option<(u64, u64)> {
    let start = offset.div_ceil(MIB) * MIB;
    let end = (offset + length) / MIB * MIB;
    (end > start && end - start >= 16 * MIB).then(|| (start, end - start))
}

impl App {
    /// Draws the disk-management dialog. Returns `true` while it stays open.
    pub(crate) fn disk_op_dialog(&mut self, ctx: &egui::Context, op: &mut DiskOp) -> bool {
        let mut open = true;
        let mut go = false;
        let mut cancel = false;
        let title = match &op.kind {
            DiskOpKind::Format { .. } => "Format partition",
            DiskOpKind::Create { .. } => "New partition",
            DiskOpKind::Delete { .. } => "Delete partition",
            DiskOpKind::Resize { .. } => "Resize partition",
            DiskOpKind::Initialize { .. } => "Initialize disk",
        };
        egui::Window::new(title)
            .id(egui::Id::unique("disk-op"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .show(ctx, |ui| {
                ui.set_max_width(440.0);
                match &op.kind {
                    DiskOpKind::Format { name, .. } => {
                        ui.label(format!("Everything on {name} will be erased."));
                    }
                    DiskOpKind::Delete { name, .. } => {
                        ui.label(format!(
                            "{name} and everything on it will be deleted. The space becomes \
                             unallocated."
                        ));
                    }
                    DiskOpKind::Initialize { title, .. } => {
                        ui.label(format!(
                            "{title} is blank. Initializing writes a GPT partition table so \
                             partitions can be created."
                        ));
                    }
                    DiskOpKind::Create { max, .. } => {
                        ui.label(format!("Up to {} of unallocated space.", format_size(*max)));
                    }
                    DiskOpKind::Resize {
                        name, used, max, ..
                    } => {
                        ui.label(format!(
                            "{name}: grow into the free space right after it (up to {}) or \
                             shrink it. Files are kept.",
                            format_size(*max)
                        ));
                        if let Some(u) = used {
                            ui.label(
                                RichText::new(format!(
                                    "{} is in use; Windows may need more room than that.",
                                    format_size(*u)
                                ))
                                .weak(),
                            );
                        }
                    }
                }
                ui.add_space(6.0);
                if matches!(
                    op.kind,
                    DiskOpKind::Create { .. } | DiskOpKind::Resize { .. }
                ) {
                    ui.horizontal(|ui| {
                        ui.label("Size");
                        ui.add(egui::TextEdit::singleline(&mut op.size_gb).desired_width(90.0));
                        ui.label("GB");
                    });
                }
                if matches!(
                    op.kind,
                    DiskOpKind::Format { .. } | DiskOpKind::Create { .. }
                ) {
                    egui::ComboBox::from_label("File system")
                        .selected_text(op.fs.name())
                        .show_ui(ui, |ui| {
                            for fs in FsChoice::ALL {
                                ui.selectable_value(&mut op.fs, fs, fs.name());
                            }
                        });
                    ui.horizontal(|ui| {
                        ui.label("Label");
                        ui.add(egui::TextEdit::singleline(&mut op.label).desired_width(200.0));
                    });
                    if matches!(op.kind, DiskOpKind::Format { .. }) {
                        ui.checkbox(&mut op.quick, "Quick format")
                            .on_hover_text("A full format also checks every sector (slow).");
                    }
                }
                if op.erases() {
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(format!("Type {CONFIRM_WORD} to continue."))
                            .color(ui.visuals().warn_fg_color),
                    );
                    ui.add(egui::TextEdit::singleline(&mut op.confirm).desired_width(120.0));
                }
                ui.label(
                    RichText::new("Windows asks for administrator permission.")
                        .small()
                        .weak(),
                );
                if let Some(e) = &op.error {
                    ui.label(RichText::new(e).color(ui.visuals().error_fg_color));
                }
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let ready = !op.erases() || op.confirm.trim() == CONFIRM_WORD;
                    if ui.add_enabled(ready, egui::Button::new(title)).clicked() {
                        go = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            });
        if go {
            match request(op) {
                Ok(action) => {
                    let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
                    self.notify(format!("{title}…"));
                    thread::spawn(move || {
                        let result = crate::winhelper::perform(HelperRequest {
                            version: HELPER_PROTOCOL_VERSION,
                            action,
                        });
                        if tx.send(Msg::StorageOperation(result)).is_ok() {
                            ctx.request_repaint();
                        }
                    });
                    return false;
                }
                Err(e) => op.error = Some(e),
            }
        }
        open && !cancel
    }
}

/// Builds the helper request from the dialog, checking what can be checked here.
fn request(op: &DiskOp) -> Result<HelperAction, String> {
    let label = op.label.trim().to_owned();
    let check_label = || label_problem(op.fs, &label).map_or(Ok(()), Err);
    Ok(match &op.kind {
        DiskOpKind::Format { part, .. } => {
            check_label()?;
            HelperAction::FormatPartition {
                part: *part,
                fs: op.fs,
                label,
                quick: op.quick,
            }
        }
        DiskOpKind::Create { disk, offset, max } => {
            check_label()?;
            let size = parse_gb(&op.size_gb)
                .ok_or("Enter the size in GB.")?
                .min(*max);
            if size < 16 * MIB {
                return Err("A new partition needs at least 16 MB.".into());
            }
            if op.fs.max_size().is_some_and(|m| size > m) {
                return Err("Windows formats FAT32 only up to 32 GB. Choose exFAT or NTFS.".into());
            }
            HelperAction::CreatePartition {
                disk: *disk,
                offset: *offset,
                size,
                fs: op.fs,
                label,
            }
        }
        DiskOpKind::Delete { part, .. } => HelperAction::DeletePartition { part: *part },
        DiskOpKind::Resize {
            part, used, max, ..
        } => {
            let new_length = parse_gb(&op.size_gb).ok_or("Enter the size in GB.")?;
            if new_length > *max {
                return Err(format!("It can grow to {} at the most.", format_size(*max)));
            }
            if used.is_some_and(|u| new_length <= u) {
                return Err("That's smaller than the files on it.".into());
            }
            if new_length == part.length {
                return Err("That's its current size.".into());
            }
            HelperAction::ResizePartition {
                part: *part,
                new_length,
            }
        }
        DiskOpKind::Initialize { disk, .. } => HelperAction::InitializeDisk { disk: *disk },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn part() -> PartRef {
        PartRef {
            disk: DiskRef {
                number: 1,
                size: 1 << 40,
            },
            number: 1,
            offset: MIB,
            length: 10 << 30,
        }
    }

    #[test]
    fn sizes_and_free_ranges_are_whole_mebibytes() {
        assert_eq!(parse_gb("1"), Some(1 << 30));
        assert_eq!(parse_gb("0,5"), Some(512 * MIB));
        assert_eq!(parse_gb("-1"), None);
        assert_eq!(parse_gb("abc"), None);
        assert_eq!(aligned_free(17_408, 100 * MIB), Some((MIB, 99 * MIB)));
        assert_eq!(aligned_free(0, 8 * MIB), None);
    }

    #[test]
    fn requests_are_checked_before_asking_for_admin() {
        let mut op = DiskOp::new(DiskOpKind::Resize {
            part: part(),
            name: "D:".into(),
            used: Some(4 << 30),
            max: 20 << 30,
        });
        op.size_gb = "3".into();
        assert!(request(&op).unwrap_err().contains("smaller"));
        op.size_gb = "30".into();
        assert!(request(&op).is_err());
        op.size_gb = "15".into();
        assert_eq!(
            request(&op).unwrap(),
            HelperAction::ResizePartition {
                part: part(),
                new_length: 15 << 30
            }
        );
        let mut create = DiskOp::new(DiskOpKind::Create {
            disk: part().disk,
            offset: MIB,
            max: 64 << 30,
        });
        create.fs = FsChoice::Fat32;
        assert!(request(&create).unwrap_err().contains("FAT32"));
        create.fs = FsChoice::ExFat;
        create.label = "way too long for exfat".into();
        assert!(request(&create).is_err());
        let format = DiskOp::new(DiskOpKind::Format {
            part: part(),
            name: "D:".into(),
        });
        assert!(format.erases());
    }
}
