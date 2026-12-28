use crate::app::state::persistence::{ConfigId, ConfigIssue};
use egui::{self, ScrollArea};

pub(super) enum Action {
    Retry(ConfigId),
    Review(ConfigId),
    Preserve(ConfigId),
    Cancel(ConfigId),
    Folder(ConfigId),
    Dismiss(ConfigId),
    Hide,
}

pub(super) fn show(ctx: &egui::Context, issues: &[ConfigIssue]) -> Option<Action> {
    if issues.is_empty() {
        return None;
    }
    let mut action = None;
    let mut open = true;
    egui::Window::new("Configuration recovery")
        .id(egui::Id::unique("configuration-recovery"))
        .default_width(560.0)
        .open(&mut open)
        .show(ctx, |ui| {
            ui.label("Original files and your live changes are retained. Resolve this here, or close the app without saving these changes; the files on disk stay as they are.");
            ScrollArea::vertical().max_height(430.0).show(ui, |ui| {
                for issue in issues {
                    ui.separator();
                    ui.strong(issue.name);
                    if let Some(path) = &issue.path {
                        ui.label(path.display().to_string());
                    }
                    if let Some(error) = &issue.error {
                        crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
                    }
                    if issue.busy {
                        ui.spinner();
                        ui.label("Waiting for configuration work to finish...");
                    } else if issue.reviewing {
                        ui.label("Review captured the existing primary and recovery entries. Continuing preserves both exact files and a copy of the current in-memory state, then saves the current state as the new primary. It does not merge external changes or replay file operations.");
                        ui.horizontal(|ui| {
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::SHIELD, "Preserve files and save current state")).clicked() {
                                action = Some(Action::Preserve(issue.id));
                            }
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CLOSE, "Cancel review")).clicked() {
                                action = Some(Action::Cancel(issue.id));
                            }
                        });
                    } else if issue.error.is_some() {
                        ui.horizontal(|ui| {
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::REFRESH, "Retry saving")).clicked() {
                                action = Some(Action::Retry(issue.id));
                            }
                            if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::SHIELD, "Review recovery")).clicked() {
                                action = Some(Action::Review(issue.id));
                            }
                        });
                        ui.label("Unreadable, corrupt, future-version or recovery-blocked input is never reset by Retry. Repair it and restart, or explicitly preserve it and select the current state.");
                    }
                    if !issue.preserved.is_empty() {
                        ui.label("Recovery completed. Preserved copies:");
                        for path in &issue.preserved {
                            ui.label(path.display().to_string());
                        }
                        if ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::CHECK, "Done")).clicked() {
                            action = Some(Action::Dismiss(issue.id));
                        }
                    }
                    if issue.path.is_some() && ui.add(crate::ui::widgets::icon_text(crate::theme::glyph::FOLDER_OPEN, "Show configuration folder")).clicked() {
                        action = Some(Action::Folder(issue.id));
                    }
                }
            });
        });
    if !open {
        action = Some(Action::Hide);
    }
    action
}
