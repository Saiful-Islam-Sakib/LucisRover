//! Disk management in the Storage window: format, create, delete and resize partitions and
//! initialize blank disks. Off until the user turns it on; the disk Windows runs from is never
//! offered; erasing anything needs "ERASE" typed. The work is done by the elevated helper, which
//! re-checks everything (see `lucis-rover-helper/src/diskadmin.rs`).

use eframe::egui::{self, RichText};
use lucis_rover_core::format::format_size;
use lucis_rover_storage::helper::FsChoice;

pub(crate) use super::state::{
    CONFIRM_WORD, DiskOp, DiskOpKind, aligned_free, disk_ref, free_after, is_windows_disk,
    marks_windows_disk, part_ref,
};

pub(super) struct Outcome {
    pub(super) go: bool,
    pub(super) open: bool,
    pub(super) title: &'static str,
}

pub(super) fn show(ctx: &egui::Context, op: &mut DiskOp, busy: bool) -> Outcome {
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
                crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, e);
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let ready = (!op.erases() || op.confirm.trim() == CONFIRM_WORD) && !busy;
                if ui.add_enabled(ready, egui::Button::new(title)).clicked() {
                    go = true;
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
        });

    Outcome {
        go,
        open: open && !cancel,
        title,
    }
}
