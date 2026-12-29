//! Settings/About page and privacy-safe diagnostic preview.

use super::super::widgets::{row, section, shown};
use crate::{
    theme::{Theme, glyph},
    tools::{Comp, Presence, State as ComponentsState},
};
use eframe::egui::{self, RichText, Ui};

pub(in crate::features::settings) const DESCRIPTION: &str = "Lucis means clear and glowing with light—reflecting our sleek, frosted-glass design and clutter-free layout—while also carrying the initials of creator Saiful Islam Sakib (SIS). Rover stands for fast, effortless exploration, helping you find and organize any file on your Windows PC in an instant.";

const SUMMARY_LIMIT: usize = 8192;
/// The project's home; the installer's Add/Remove Programs entry links to the same pages.
const PROJECT_URL: &str = "https://github.com/Saiful-Islam-Sakib/LucisRover";
const LINKS: [(&str, &str); 3] = [
    ("Project page", ""),
    ("Report an issue", "/issues"),
    ("Releases", "/releases"),
];
const LOGO_SIZE: f32 = 48.0;
const APACHE_LICENSE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../LICENSE"));
const PROJECT_NOTICE: &str = include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../NOTICE"));
const THIRD_PARTY_NOTICES: &str = include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../THIRD-PARTY-NOTICES.md"
));

/// The app logo as a texture, decoded once per context from the embedded window icon.
fn logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::unique("settings-about-logo");
    if let Some(texture) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(texture);
    }
    let icon = crate::ui::app_icon::app_icon()?;
    let size = [icon.width as usize, icon.height as usize];
    let texture = ctx.load_texture(
        "settings-about-logo",
        egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba),
        egui::TextureOptions::LINEAR,
    );
    ctx.data_mut(|d| d.insert_temp(id, texture.clone()));
    Some(texture)
}

pub(in crate::features::settings) enum Outcome {
    Refresh,
    Copy(String),
}

pub(in crate::features::settings) fn page(
    ui: &mut Ui,
    t: &Theme,
    components: &ComponentsState,
    windows_version: &Result<String, String>,
    build_id: Option<&str>,
    architecture: &str,
    preview_open: &mut bool,
) -> Option<Outcome> {
    let mut outcome = None;
    section(ui, "ABOUT LUCIS ROVER", t);
    if shown(ui, t, &format!("Lucis Rover {}", DESCRIPTION)) {
        ui.horizontal(|ui| {
            if let Some(logo) = logo(ui.ctx()) {
                ui.image((logo.id(), egui::vec2(LOGO_SIZE, LOGO_SIZE)));
            }
            ui.label(
                RichText::new("Lucis Rover")
                    .size(t.small() + 8.0)
                    .strong()
                    .color(t.text),
            );
        });
        ui.add_space(4.0);
        ui.label(
            RichText::new(DESCRIPTION)
                .size(t.small() + 1.0)
                .color(t.text),
        );
        ui.add_space(8.0);
    }
    if shown(
        ui,
        t,
        "Project page website GitHub source Report an issue bug support Releases download",
    ) {
        ui.horizontal_wrapped(|ui| {
            for (label, path) in LINKS {
                ui.hyperlink_to(label, format!("{PROJECT_URL}{path}"))
                    .on_hover_text(format!("Open {PROJECT_URL}{path} in your browser"));
            }
        });
        ui.add_space(8.0);
    }

    section(ui, "APPLICATION", t);
    row(ui, t, "Version", "Application version", |ui| {
        ui.label(format!("Lucis Rover {}", crate::update::VERSION));
    });
    row(
        ui,
        t,
        "Build",
        "Commit identifier when supplied by the source checkout or build",
        |ui| {
            ui.label(build_id.unwrap_or("Unavailable"));
        },
    );
    row(
        ui,
        t,
        "Architecture",
        "Target architecture of this application",
        |ui| {
            ui.label(architecture);
        },
    );
    row(
        ui,
        t,
        "Windows",
        "Windows NT version and build",
        |ui| match windows_version {
            Ok(version) => {
                ui.label(version);
            }
            Err(error) => {
                ui.colored_label(t.danger, format!("Unavailable: {error}"));
            }
        },
    );
    if shown(ui, t, "Developed By Saiful Islam Sakib author") {
        ui.label(
            RichText::new("Developed By Saiful Islam Sakib")
                .size(t.small())
                .color(t.muted),
        );
        ui.add_space(8.0);
    }

    section(ui, "INSTALLED COMPONENTS", t);
    let mut installed = 0;
    for component in Comp::ALL {
        let Some(status) = component_status(components, component) else {
            continue;
        };
        installed += usize::from(matches!(
            crate::tools::presence(components.info.get(&component), components.detected),
            Presence::Installed
        ));
        row(ui, t, component.label(), &status, |_| {});
    }
    if installed == 0
        && components.detected
        && components.info.values().all(|info| !info.installed())
        && shown(ui, t, "No installed optional components were detected")
    {
        ui.label(
            RichText::new("No installed optional components were detected.")
                .size(t.small())
                .color(t.muted),
        );
    } else if !components.detected && shown(ui, t, "Optional component inventory not verified") {
        ui.label(
            RichText::new("The optional-component inventory has not been verified yet.")
                .size(t.small())
                .color(t.muted),
        );
    }

    ui.horizontal_wrapped(|ui| {
        ui.add_enabled_ui(
            components.busy.is_none() && !components.requests_blocked,
            |ui| {
                if crate::ui::widgets::ghost_button(
                    ui,
                    t,
                    Some(glyph::REFRESH),
                    "Refresh component information",
                    false,
                )
                .clicked()
                {
                    outcome = Some(Outcome::Refresh);
                }
            },
        );
        if let Some(message) = &components.message {
            match message {
                Ok(text) if !text.is_empty() => {
                    ui.label(RichText::new(text).size(t.small()).color(t.muted));
                }
                Err(error) => {
                    crate::ui::widgets::message_bar(ui, crate::ui::widgets::Severity::Error, error);
                }
                Ok(_) => {}
            }
        }
    });

    section(ui, "DIAGNOSTIC SUMMARY", t);
    if shown(
        ui,
        t,
        "Preview copy system information version Windows build components privacy",
    ) && crate::ui::widgets::ghost_button(
        ui,
        t,
        Some(glyph::INFO),
        if *preview_open {
            "Hide preview"
        } else {
            "Preview system information"
        },
        false,
    )
    .clicked()
    {
        *preview_open = !*preview_open;
    }
    if *preview_open {
        let mut preview = diagnostic_summary(components, windows_version, build_id, architecture);
        ui.add_space(6.0);
        ui.label(
            RichText::new(
                "Review this bounded summary before copying. It excludes account names, local paths and credentials.",
            )
            .size(t.small())
            .color(t.muted),
        );
        ui.add(
            egui::TextEdit::multiline(&mut preview)
                .id_salt("about-diagnostic-preview")
                .font(egui::TextStyle::Monospace)
                .desired_rows(8)
                .desired_width(ui.available_width())
                .interactive(false),
        );
        ui.horizontal(|ui| {
            if crate::ui::widgets::ghost_button(ui, t, Some(glyph::COPY), "Copy preview", false)
                .clicked()
            {
                outcome = Some(Outcome::Copy(preview.clone()));
            }
            if ui
                .add(crate::ui::widgets::icon_text(
                    crate::theme::glyph::CLOSE,
                    "Cancel",
                ))
                .clicked()
            {
                *preview_open = false;
            }
        });
    }

    section(ui, "LICENSES & CREDITS", t);
    ui.collapsing("Lucis Rover — Apache-2.0", |ui| {
        egui::ScrollArea::vertical()
            .max_height(220.0)
            .show(ui, |ui| {
                ui.add(egui::Label::new(APACHE_LICENSE).wrap());
            });
    });
    ui.collapsing("Project and bundled-tool notices", |ui| {
        ui.label(PROJECT_NOTICE);
    });
    ui.collapsing("Compiled Rust dependency notices", |ui| {
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                ui.add(egui::Label::new(THIRD_PARTY_NOTICES).wrap());
            });
    });

    outcome
}

fn component_status(state: &ComponentsState, component: Comp) -> Option<String> {
    let info = state.info.get(&component);
    match crate::tools::presence(info, state.detected) {
        Presence::Installed => {
            let Some(info) = info else {
                return Some("Status not verified".to_owned());
            };
            let version = info
                .version
                .as_deref()
                .map(|version| format!("Version {version}"))
                .unwrap_or_else(|| "Version unavailable".to_owned());
            Some(if info.bundled {
                format!("Bundled with Lucis Rover · {version}")
            } else {
                format!("Installed · {version}")
            })
        }
        Presence::Unknown if info.is_some() => Some("Status not verified".to_owned()),
        Presence::Unknown => None,
        Presence::Failed(_) => {
            Some("Could not verify; see Settings › Components for details.".to_owned())
        }
        Presence::Missing => None,
    }
}

pub(crate) fn diagnostic_summary(
    components: &ComponentsState,
    windows_version: &Result<String, String>,
    build_id: Option<&str>,
    architecture: &str,
) -> String {
    let mut lines = vec![
        "Lucis Rover diagnostic summary".to_owned(),
        format!("Version: {}", crate::update::VERSION),
        format!("Build: {}", build_id.unwrap_or("Unavailable")),
        format!("Architecture: {architecture}"),
        format!(
            "Windows version: {}",
            windows_version
                .as_ref()
                .map(String::as_str)
                .unwrap_or("Unavailable; see Settings > About")
        ),
        "Installed components:".to_owned(),
    ];
    for component in Comp::ALL {
        if let Some(status) = component_status(components, component) {
            lines.push(format!("{}: {status}", component.label()));
        }
    }
    if !components.detected {
        lines.push("Component inventory: not verified".to_owned());
    } else if components.detected
        && components
            .info
            .values()
            .all(|info| !info.installed() && info.error.is_none())
    {
        lines.push("No installed optional components were detected.".to_owned());
    }
    let mut summary = lines.join("\n");
    if summary.len() > SUMMARY_LIMIT {
        let mut end = SUMMARY_LIMIT;
        while !summary.is_char_boundary(end) {
            end -= 1;
        }
        summary.truncate(end);
    }
    summary
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::tools::{Comp, Info, State};

    use super::*;

    #[test]
    fn project_links_open_the_projects_https_pages() {
        let urls: Vec<String> = LINKS
            .iter()
            .map(|(_, path)| format!("{PROJECT_URL}{path}"))
            .collect();
        assert_eq!(
            urls,
            [
                "https://github.com/Saiful-Islam-Sakib/LucisRover",
                "https://github.com/Saiful-Islam-Sakib/LucisRover/issues",
                "https://github.com/Saiful-Islam-Sakib/LucisRover/releases",
            ]
        );
        let labels: std::collections::HashSet<_> = LINKS.iter().map(|(label, _)| label).collect();
        assert_eq!(labels.len(), LINKS.len());
    }

    #[test]
    fn about_logo_is_decoded_once_per_context_and_reused() {
        let context = egui::Context::default();
        let first = logo(&context).expect("the embedded logo decodes");
        let second = logo(&context).expect("the cached logo is returned");
        assert_eq!(first.id(), second.id());
        assert_eq!(first.resolution(), [256, 256]);
    }

    #[test]
    fn about_page_renders_the_logo_and_links_without_an_outcome() {
        let context = egui::Context::default();
        let components = State::default();
        let mut outcome = None;
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            let theme = Theme::get(ui.ctx());
            outcome = page(
                ui,
                &theme,
                &components,
                &Ok("10.0.26300".into()),
                None,
                "x86_64",
                &mut false,
            );
        });
        output.textures_delta.clear();
        assert!(outcome.is_none());
        let id = egui::Id::unique("settings-about-logo");
        assert!(
            context
                .data(|d| d.get_temp::<egui::TextureHandle>(id))
                .is_some()
        );
    }

    #[test]
    fn summary_includes_verified_versions_without_paths_or_raw_diagnostics() {
        let mut components = State {
            detected: true,
            ..State::default()
        };
        components.info.insert(
            Comp::Git,
            Info {
                path: Some(PathBuf::from(r"C:\Users\person\Git\bin\git.exe")),
                version: Some("2.48.1".into()),
                ..Info::default()
            },
        );
        components.info.insert(
            Comp::Rclone,
            Info {
                path: Some(PathBuf::from(r"C:\Users\person\AppData\rclone.exe")),
                bundled: true,
                error: Some(r"failed at C:\Users\person with token=secret".into()),
                ..Info::default()
            },
        );
        components.info.insert(
            Comp::Wsl,
            Info {
                error: Some("execution failed: private diagnostic".into()),
                ..Info::default()
            },
        );

        let summary = diagnostic_summary(
            &components,
            &Ok("10.0.26100".into()),
            Some("abcdef012345"),
            "x64",
        );

        assert!(summary.contains("Git: Installed · Version 2.48.1"));
        assert!(summary.contains("rclone: Bundled with Lucis Rover · Version unavailable"));
        assert!(summary.contains("Windows Subsystem for Linux: Could not verify"));
        assert!(!summary.contains("C:\\Users"));
        assert!(!summary.contains("person"));
        assert!(!summary.contains("secret"));
        assert!(!summary.contains("private diagnostic"));
        assert!(!summary.contains("Not installed"));
    }

    #[test]
    fn unverified_component_detection_never_claims_absence() {
        let mut components = State::default();
        components.info.insert(
            Comp::Git,
            Info {
                error: Some("probe failed".into()),
                ..Info::default()
            },
        );
        let summary = diagnostic_summary(&components, &Err("native failure".into()), None, "x64");
        assert!(summary.contains("Git: Could not verify"));
        assert!(summary.contains("Component inventory: not verified"));
        assert!(summary.contains("Windows version: Unavailable"));
        assert!(!summary.contains("probe failed"));
        assert!(!summary.contains("native failure"));
        assert!(!summary.contains("Not installed"));
    }

    #[test]
    fn offline_license_and_notice_material_is_embedded() {
        assert!(APACHE_LICENSE.contains("Apache License"));
        assert!(PROJECT_NOTICE.contains("Copyright 2026 Saiful Islam Sakib"));
        assert!(THIRD_PARTY_NOTICES.contains("Third-party software notices"));
    }
}
