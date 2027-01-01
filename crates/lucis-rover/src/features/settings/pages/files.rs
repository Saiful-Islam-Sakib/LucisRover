//! Settings pages/files.

use super::super::widgets::{choice, optional_toggle, section, toggle};
use crate::settings::Settings;
use crate::theme::Theme;
use eframe::egui::Ui;
use lucis_rover_core::format::{DateStyle, SizeUnits};

pub(in crate::features::settings) fn files(
    ui: &mut Ui,
    s: &mut Settings,
    t: &Theme,
    components: &crate::tools::State,
    shells: Option<&[crate::services::terminal::Shell]>,
) {
    section(ui, "Visibility", t);
    toggle(
        ui,
        t,
        "Show hidden files and folders",
        "Hidden items appear faded (Ctrl+H)",
        &mut s.show_hidden,
    );
    toggle(
        ui,
        t,
        "Show protected operating system files",
        "Items marked both hidden and system, like desktop.ini",
        &mut s.show_protected,
    );
    toggle(
        ui,
        t,
        "Hide extensions for known file types",
        "Extensions stay visible for unregistered types",
        &mut s.hide_extensions,
    );
    section(ui, "Display", t);
    toggle(
        ui,
        t,
        "Color compressed and encrypted files",
        "NTFS-compressed names in blue, encrypted names in green",
        &mut s.color_compressed,
    );
    toggle(
        ui,
        t,
        "Folder tips",
        "Hovering a folder shows its size and first few items",
        &mut s.folder_tips,
    );
    toggle(
        ui,
        t,
        "Folder sizes",
        "Show the size of folders in the Size column (local drives; worked out in the background)",
        &mut s.folder_sizes,
    );
    let git_ready = crate::tools::ready(components, crate::tools::Comp::Git);
    optional_toggle(
        ui,
        t,
        "Git status",
        "Mark changed, new and ignored files in Git repositories (needs Git installed)",
        &mut s.git_status,
        git_ready,
        "Git isn't detected. Install or recheck it in Settings › Components.",
    );
    toggle(
        ui,
        t,
        "Terminal follows the folder",
        "The terminal panel (Ctrl+`) changes to the folder you browse when it's at a prompt",
        &mut s.terminal_follow,
    );
    default_shell(ui, t, &mut s.default_shell, shells);
    toggle(
        ui,
        t,
        "Item check boxes",
        "Select several items with the mouse without holding Ctrl",
        &mut s.checkboxes,
    );
    choice(
        ui,
        t,
        "Size units",
        "How file sizes are written",
        &mut s.size_units,
        &[
            (SizeUnits::Windows, "KB, MB (Windows)"),
            (SizeUnits::Iec, "KiB, MiB (IEC)"),
            (SizeUnits::Decimal, "kB, MB (decimal)"),
        ],
    );
    choice(
        ui,
        t,
        "Dates",
        "How modification times are written",
        &mut s.date_style,
        &[
            (DateStyle::Absolute, "2024-03-14 10:42"),
            (DateStyle::Relative, "Today, 10:42"),
        ],
    );
}

/// "Default shell": the installed shells, plus the current choice even when it's gone.
fn default_shell(
    ui: &mut Ui,
    t: &Theme,
    value: &mut Option<crate::services::terminal::Shell>,
    shells: Option<&[crate::services::terminal::Shell]>,
) {
    let mut options: Vec<(Option<_>, String)> = vec![(
        None,
        "Automatic (PowerShell 7, else Windows PowerShell)".into(),
    )];
    options.extend(
        shells
            .unwrap_or_default()
            .iter()
            .map(|shell| (Some(shell.clone()), shell.label())),
    );
    if let Some(current) = value.as_ref()
        && !options
            .iter()
            .any(|(shell, _)| shell.as_ref() == Some(current))
    {
        let label = if shells.is_some() {
            format!("{} (not found)", current.label())
        } else {
            current.label()
        };
        options.push((Some(current.clone()), label));
    }
    let options: Vec<_> = options
        .iter()
        .map(|(shell, label)| (shell.clone(), label.as_str()))
        .collect();
    choice(
        ui,
        t,
        "Default shell",
        "The shell the terminal panel's New terminal button opens; the arrow beside it opens any other",
        value,
        &options,
    );
}
